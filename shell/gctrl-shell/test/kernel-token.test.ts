import { describe, it, expect } from "vitest"
import { mkdtempSync, writeFileSync, mkdirSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { Effect, Either, Layer, Schema } from "effect"
import { HttpClient, HttpClientResponse } from "@effect/platform"
import {
  gctrlDataDir,
  isLoopbackUrl,
  resolveKernelToken,
} from "../src/lib/kernel-token"
import { HttpKernelClientLive } from "../src/adapters/HttpKernelClient"
import { KernelClient } from "../src/services/KernelClient"

const tmp = () => mkdtempSync(join(tmpdir(), "gctrl-token-"))

describe("resolveKernelToken", () => {
  it("prefers GCTRL_API_TOKEN over the file", () => {
    const dir = tmp()
    const path = join(dir, "api-token")
    writeFileSync(path, "from-file\n")
    expect(resolveKernelToken({ GCTRL_API_TOKEN: "from-env" }, path)).toBe("from-env")
  })

  it("falls back to the trimmed file when the env var is empty or unset", () => {
    const dir = tmp()
    const path = join(dir, "api-token")
    writeFileSync(path, "from-file\n")
    expect(resolveKernelToken({ GCTRL_API_TOKEN: " " }, path)).toBe("from-file")
    expect(resolveKernelToken({}, path)).toBe("from-file")
  })

  it("returns undefined when neither exists", () => {
    expect(resolveKernelToken({}, join(tmp(), "missing"))).toBeUndefined()
  })
})

describe("gctrlDataDir", () => {
  it("uses Application Support on macOS", () => {
    expect(gctrlDataDir("/h", "darwin", () => false)).toBe(
      "/h/Library/Application Support/gctrl",
    )
  })

  it("keeps a legacy macOS install that holds a database", () => {
    const home = tmp()
    mkdirSync(join(home, ".local/share/gctrl"), { recursive: true })
    writeFileSync(join(home, ".local/share/gctrl/gctrl.duckdb"), "")
    expect(gctrlDataDir(home, "darwin")).toBe(join(home, ".local/share/gctrl"))
  })

  it("uses XDG data on Linux", () => {
    expect(gctrlDataDir("/h", "linux", () => true)).toBe("/h/.local/share/gctrl")
  })
})

describe("isLoopbackUrl", () => {
  it("accepts loopback hosts only", () => {
    for (const u of [
      "http://localhost:4318",
      "http://127.0.0.1:4319/v1/chat/completions",
      "http://[::1]:4318",
    ]) {
      expect(isLoopbackUrl(u), u).toBe(true)
    }
    for (const u of [
      "https://api.example.com/v1",
      "http://127.0.0.1.example.com",
      "not a url",
    ]) {
      expect(isLoopbackUrl(u), u).toBe(false)
    }
  })
})

/** HttpClient that records the Authorization header and answers `status`. */
const recordingClient = (status: number, seen: Array<string | undefined>) =>
  Layer.succeed(
    HttpClient.HttpClient,
    HttpClient.make((request) => {
      seen.push(request.headers["authorization"])
      return Effect.succeed(
        HttpClientResponse.fromWeb(
          request,
          new Response(status === 200 ? "[]" : "{\"error\":\"unauthorized\"}", {
            status,
            headers: { "content-type": "application/json" },
          }),
        ),
      )
    }),
  )

const listSessions = Effect.gen(function* () {
  const kernel = yield* KernelClient
  return yield* kernel.get("/api/sessions", Schema.Array(Schema.Unknown))
})

describe("HttpKernelClient auth", () => {
  it("sends the token as a bearer header", async () => {
    const seen: Array<string | undefined> = []
    const layer = HttpKernelClientLive("http://localhost:4318", "tok-123").pipe(
      Layer.provide(recordingClient(200, seen)),
    )
    await Effect.runPromise(listSessions.pipe(Effect.provide(layer)))
    expect(seen).toEqual(["Bearer tok-123"])
  })

  it("sends no header without a token", async () => {
    const seen: Array<string | undefined> = []
    const layer = HttpKernelClientLive("http://localhost:4318", undefined).pipe(
      Layer.provide(recordingClient(200, seen)),
    )
    await Effect.runPromise(listSessions.pipe(Effect.provide(layer)))
    expect(seen).toEqual([undefined])
  })

  it("does not resolve a token for a non-loopback base URL", async () => {
    const seen: Array<string | undefined> = []
    const layer = HttpKernelClientLive("https://kernel.example.com").pipe(
      Layer.provide(recordingClient(200, seen)),
    )
    await Effect.runPromise(listSessions.pipe(Effect.provide(layer)))
    expect(seen).toEqual([undefined])
  })

  it("maps 401 to an actionable KernelError", async () => {
    const layer = HttpKernelClientLive("http://localhost:4318", "wrong").pipe(
      Layer.provide(recordingClient(401, [])),
    )
    const result = await Effect.runPromise(
      Effect.either(listSessions.pipe(Effect.provide(layer))),
    )
    expect(Either.isLeft(result)).toBe(true)
    if (Either.isLeft(result)) {
      expect(result.left.message).toContain("GCTRL_API_TOKEN")
    }
  })
})
