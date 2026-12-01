//! The kernel API token. Rules: desktop-gpui.md § Kernel Client.
//!
//! - The token is `GCTRL_API_TOKEN` when set, else `<data dir>/api-token`.
//! - The client sends it only to a kernel that has proven it holds the same
//!   token: `GET /api/auth/proof?nonce=<hex>`, sent without the token,
//!   answers `{"proof": hex(HMAC-SHA256(key = token, message = nonce))}`.
//!   A process on the port that cannot prove it never receives the token.

use super::client::{KernelClient, KernelError, KernelResult, Request};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

pub const TOKEN_ENV: &str = "GCTRL_API_TOKEN";
pub const TOKEN_FILE: &str = "api-token";
pub const PROOF_PATH: &str = "/api/auth/proof";
pub const PROOF_TIMEOUT: Duration = Duration::from_secs(2);

type HmacSha256 = Hmac<Sha256>;

/// Where the token comes from: the env var, else the kernel's token file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenSource {
    env: Option<String>,
    file: PathBuf,
}

impl TokenSource {
    pub fn new(env: Option<String>, file: PathBuf) -> Self {
        Self {
            env: env.filter(|v| !v.trim().is_empty()),
            file,
        }
    }

    /// `GCTRL_API_TOKEN`, else `<data_dir>/api-token`.
    pub fn from_env(data_dir: &Path) -> Self {
        Self::new(std::env::var(TOKEN_ENV).ok(), data_dir.join(TOKEN_FILE))
    }

    /// The token, read now; `None` when the env var is unset and the file
    /// is missing or empty.
    pub fn read(&self) -> Option<String> {
        let raw = match &self.env {
            Some(v) => v.clone(),
            None => std::fs::read_to_string(&self.file).ok()?,
        };
        let token = raw.trim();
        (!token.is_empty()).then(|| token.to_string())
    }

    fn describe(&self) -> String {
        match self.env {
            Some(_) => TOKEN_ENV.to_string(),
            None => self.file.display().to_string(),
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

/// 32 hex characters from the OS random source.
pub fn nonce() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| format!("no OS randomness for the nonce: {e}"))?;
    Ok(hex(&bytes))
}

fn mac(token: &str, nonce: &str) -> HmacSha256 {
    let mut mac = HmacSha256::new_from_slice(token.as_bytes()).expect("HMAC takes any key length");
    mac.update(nonce.as_bytes());
    mac
}

/// The proof a kernel holding `token` answers for `nonce`.
pub fn proof(token: &str, nonce: &str) -> String {
    hex(&mac(token, nonce).finalize().into_bytes())
}

/// `answer` is the proof for `nonce` under `token`, compared in constant
/// time.
pub fn verify(token: &str, nonce: &str, answer: &str) -> bool {
    unhex(answer).is_some_and(|bytes| mac(token, nonce).verify_slice(&bytes).is_ok())
}

/// What a proof request found on the port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Proof {
    /// The kernel holds this token.
    Verified(String),
    /// Nothing answered.
    Unreachable(String),
    /// Something answered but did not prove it holds the token.
    Refused(String),
}

/// Ask whatever serves `client` to prove it holds the token. The request
/// carries no token; the token is read only after an answer arrives, so a
/// kernel that creates the file at startup is proven on its first answer.
pub fn prove(client: &dyn KernelClient, tokens: &TokenSource, timeout: Duration) -> Proof {
    let nonce = match nonce() {
        Ok(n) => n,
        Err(e) => return Proof::Refused(e),
    };
    let req = Request::get(format!("{PROOF_PATH}?nonce={nonce}"))
        .anonymous()
        .timeout(timeout);
    let answer = match client.send(req) {
        Ok(v) => v,
        Err(KernelError::Unreachable(e)) => return Proof::Unreachable(e),
        Err(KernelError::Status { status, .. }) => {
            return Proof::Refused(format!("{PROOF_PATH} answered HTTP {status}"));
        }
        Err(e) => return Proof::Refused(format!("{PROOF_PATH}: {}", e.message())),
    };
    let Some(token) = tokens.read() else {
        return Proof::Refused(format!("no API token in {}", tokens.describe()));
    };
    match answer.get("proof").and_then(|p| p.as_str()) {
        Some(p) if verify(&token, &nonce, p) => Proof::Verified(token),
        Some(_) => Proof::Refused("its proof does not match the API token".into()),
        None => Proof::Refused(format!("{PROOF_PATH} answered without a proof")),
    }
}

/// Holds the token once the kernel has proven it holds it. Until then no
/// request carries the token.
pub struct Gate {
    tokens: TokenSource,
    trusted: Mutex<Option<String>>,
}

impl Gate {
    pub fn new(tokens: TokenSource) -> Self {
        Self {
            tokens,
            trusted: Mutex::new(None),
        }
    }

    /// The token to send. Proves the kernel first when it has not proven
    /// itself since the last [`Gate::reset`], or always when `fresh`.
    pub fn token(&self, client: &dyn KernelClient, fresh: bool) -> KernelResult<String> {
        if !fresh && let Some(t) = self.trusted.lock().unwrap().clone() {
            return Ok(t);
        }
        match prove(client, &self.tokens, PROOF_TIMEOUT) {
            Proof::Verified(token) => {
                *self.trusted.lock().unwrap() = Some(token.clone());
                Ok(token)
            }
            Proof::Unreachable(e) => {
                self.reset();
                Err(KernelError::Unreachable(e))
            }
            Proof::Refused(why) => {
                self.reset();
                Err(KernelError::Untrusted(why))
            }
        }
    }

    /// Forget the proof: the next request proves the kernel again. Called
    /// when a connection fails (the process on the port may have changed)
    /// and on `401` (the token may have changed).
    pub fn reset(&self) {
        *self.trusted.lock().unwrap() = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::Method;
    use crate::kernel::fake::FakeKernel;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn source(token: &str) -> TokenSource {
        TokenSource::new(Some(token.into()), PathBuf::from("/nonexistent/api-token"))
    }

    #[test]
    fn proof_is_hex_hmac_sha256_of_the_nonce_keyed_by_the_token_text() {
        // openssl dgst -sha256 -hmac <TOKEN> over the nonce.
        let nonce = "00112233445566778899aabbccddeeff";
        let expected = "030ffc11ec49be148af4e692ad06ac01633f5fcae141bab99873e78ab06db975";
        assert_eq!(proof(TOKEN, nonce), expected);
        assert!(verify(TOKEN, nonce, expected));
        assert!(verify(TOKEN, nonce, &expected.to_uppercase()));
        assert!(!verify(TOKEN, "00112233445566778899aabbccddeef0", expected));
        assert!(!verify(TOKEN, nonce, &expected[..62]));
        assert!(!verify(TOKEN, nonce, "zz"));
        assert!(!verify(TOKEN, nonce, ""));
    }

    #[test]
    fn nonces_are_32_hex_characters_and_differ() {
        let (a, b) = (nonce().unwrap(), nonce().unwrap());
        assert_eq!(a.len(), 32);
        assert!(
            a.bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        assert_ne!(a, b);
    }

    #[test]
    fn the_env_var_wins_over_the_file_and_blank_values_count_as_unset() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(TOKEN_FILE), format!("{TOKEN}\n")).unwrap();
        let file = dir.path().join(TOKEN_FILE);
        assert_eq!(
            TokenSource::new(None, file.clone()).read().as_deref(),
            Some(TOKEN)
        );
        assert_eq!(
            TokenSource::new(Some("from-env".into()), file.clone())
                .read()
                .as_deref(),
            Some("from-env")
        );
        assert_eq!(
            TokenSource::new(Some("  ".into()), file).read().as_deref(),
            Some(TOKEN)
        );
        let missing = TokenSource::new(None, dir.path().join("absent"));
        assert_eq!(missing.read(), None);
    }

    #[test]
    fn proof_ok_trusts_the_kernel_and_the_request_carries_no_token() {
        let fake = FakeKernel::new();
        fake.prove_with(TOKEN);
        let gate = Gate::new(source(TOKEN));
        assert_eq!(gate.token(&fake, false).as_deref(), Ok(TOKEN));
        let sent = fake.sent();
        assert_eq!(sent.len(), 1);
        assert!(sent[0].anonymous);
        assert_eq!(sent[0].method, Method::Get);
        assert!(sent[0].path.starts_with("/api/auth/proof?nonce="));
        // Proven once; the next call reuses it.
        assert_eq!(gate.token(&fake, false).as_deref(), Ok(TOKEN));
        assert_eq!(fake.sent().len(), 1);
        // A fresh proof asks again.
        assert_eq!(gate.token(&fake, true).as_deref(), Ok(TOKEN));
        assert_eq!(fake.sent().len(), 2);
    }

    #[test]
    fn proof_wrong_is_untrusted() {
        let fake = FakeKernel::new();
        fake.prove_with("a-different-token");
        let gate = Gate::new(source(TOKEN));
        let err = gate.token(&fake, false).unwrap_err();
        assert!(matches!(err, KernelError::Untrusted(_)), "{err:?}");
        assert_eq!(
            err.message(),
            "not the gctrl kernel: its proof does not match the API token"
        );
    }

    #[test]
    fn proof_missing_is_untrusted() {
        // A FakeKernel without `prove_with` has no proof route: HTTP 404.
        let fake = FakeKernel::new();
        let gate = Gate::new(source(TOKEN));
        let err = gate.token(&fake, false).unwrap_err();
        assert_eq!(
            err,
            KernelError::Untrusted("/api/auth/proof answered HTTP 404".into())
        );
        // Not cached: every request asks again.
        assert!(gate.token(&fake, false).is_err());
        assert_eq!(fake.sent().len(), 2);
    }

    #[test]
    fn an_answer_without_a_token_to_check_it_is_untrusted() {
        let fake = FakeKernel::new();
        fake.prove_with(TOKEN);
        let gate = Gate::new(TokenSource::new(None, "/nonexistent/api-token".into()));
        assert_eq!(
            gate.token(&fake, false),
            Err(KernelError::Untrusted(
                "no API token in /nonexistent/api-token".into()
            ))
        );
    }

    #[test]
    fn reset_forgets_the_proof() {
        let fake = FakeKernel::new();
        fake.prove_with(TOKEN);
        let gate = Gate::new(source(TOKEN));
        gate.token(&fake, false).unwrap();
        gate.reset();
        gate.token(&fake, false).unwrap();
        assert_eq!(fake.sent().len(), 2);
    }
}
