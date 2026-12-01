// Minimal Electron app for the UI-runtime benchmark: one window that renders
// the agents-board fixture as DOM. Prints `READY <epoch_ms>` once the
// renderer has painted the cards (two animation frames after the DOM build).
//
// --updates=K  also prints `UPDATES <json ms array>` (see render.js).
// --close      closes the window after the run (and its updates) and prints
//              `CLOSED <epoch_ms>`; the app keeps running with no window, as a
//              macOS app with a status item does.
//
// Usage: electron main.cjs [--updates=K] [--close] <fixture_dir>
const { app, BrowserWindow } = require("electron")
const path = require("node:path")

const fixtureDir = path.resolve(process.argv[process.argv.length - 1])
const updatesArg = process.argv.find((a) => a.startsWith("--updates="))
const updates = updatesArg ? updatesArg.split("=")[1] : "0"
const close = process.argv.includes("--close")

app.whenReady().then(() => {
  const win = new BrowserWindow({
    width: 1280,
    height: 800,
    backgroundColor: "#09090b",
    webPreferences: { contextIsolation: true, nodeIntegration: false, sandbox: true },
  })
  const finish = () => {
    if (!close) return
    setTimeout(() => {
      win.close()
      process.stdout.write(`CLOSED ${Date.now()}\n`)
    }, 500)
  }
  win.webContents.on("console-message", (_event, _level, message) => {
    if (message === "gctrl-bench:ready") {
      process.stdout.write(`READY ${Date.now()}\n`)
      if (updates === "0") finish()
    } else if (message.startsWith("gctrl-bench:updates ")) {
      process.stdout.write(`UPDATES ${message.slice("gctrl-bench:updates ".length)}\n`)
      finish()
    }
  })
  win.loadFile(path.join(__dirname, "index.html"), {
    query: { fixture: path.join(fixtureDir, "fixture.js"), updates },
  })
})

app.on("window-all-closed", () => {
  if (!close) app.quit()
})
