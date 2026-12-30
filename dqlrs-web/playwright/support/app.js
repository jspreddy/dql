import { test as base, expect } from "@playwright/test";
import { skipArtifactShot } from "./artifacts.js";
import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const webRoot = path.resolve(here, "../..");
const fixtureRoot = path.resolve(here, "../fixtures/workspace");

function freePort() {
  return new Promise((resolve, reject) => {
    const server = net.createServer();
    server.listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      server.close(() => resolve(port));
    });
    server.on("error", reject);
  });
}

function dqlrsBinary() {
  const candidates = [
    process.env.DQLRS_BIN,
    path.resolve(webRoot, "../rust-impl/target/debug/dqlrs"),
    path.resolve(webRoot, "../rust-impl/target/release/dqlrs"),
  ].filter(Boolean);
  return candidates.find((candidate) => fs.existsSync(candidate)) || "";
}

// Run one command with `dqlrs -c` against DynamoDB Local, outside the web server.
// The cache key for a test server and its `dqlrs -c` runs. Debug builds read a raw key file from
// DQLRS_CACHE_KEY_FILE, so most tests never meet the password form. `cacheLock` tests keep the
// password-wrapped key in a file instead (DQLRS_CACHE_WRAP_FILE), with a cheap Argon2.
export function cacheKeyEnv(configHome, cacheLock = false) {
  if (!configHome) return {};
  const dir = path.join(configHome, "dqlrs");
  if (cacheLock) {
    return { DQLRS_CACHE_KEY_FILE: "", DQLRS_CACHE_WRAP_FILE: path.join(dir, "cache.key.wrap") };
  }
  return { DQLRS_CACHE_KEY_FILE: path.join(dir, "cache.key"), DQLRS_CACHE_WRAP_FILE: "" };
}

// `configHome` is the server's config folder, so a command reads the caches the server sealed.
function runCommand(binary, command, configHome) {
  // dqlrs keeps its cache in <working directory>/.dqlrs-cache, so run it in a throwaway folder.
  const cwd = fs.mkdtempSync(path.join(os.tmpdir(), "dqlrs-cmd-"));
  try {
    return spawnSync(binary, ["-c", command, "-H", "localhost", "-p", "8000"], {
      cwd,
      encoding: "utf8",
      timeout: 20_000,
      env: {
        ...process.env,
        AWS_ACCESS_KEY_ID: "fakeid",
        AWS_SECRET_ACCESS_KEY: "fakekey",
        AWS_REGION: "us-west-1",
        AWS_EC2_METADATA_DISABLED: "true",
        ...(configHome ? { XDG_CONFIG_HOME: configHome } : {}),
        ...cacheKeyEnv(configHome),
      },
    });
  } finally {
    fs.rmSync(cwd, { recursive: true, force: true });
  }
}

function dropTable(binary, name) {
  if (!binary) return;
  const result = runCommand(binary, `DROP TABLE IF EXISTS ${name}`);
  if (result.status !== 0) {
    console.warn(`DROP ${name} failed`, result.stderr || result.stdout || result.error);
  }
}

async function waitForServer(baseURL, child, log) {
  const deadline = Date.now() + 15_000;
  while (Date.now() < deadline) {
    if (child.exitCode !== null) {
      throw new Error(`server exited ${child.exitCode}\n${log()}`);
    }
    try {
      const response = await fetch(`${baseURL}/`);
      if (response.ok) return;
    } catch {
      /* retry until the port accepts connections */
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  throw new Error(`server did not start\n${log()}`);
}

// The single-use launch link `dqlrs web` prints. Opening it is how a browser gets a session.
async function waitForLaunchURL(child, log) {
  const deadline = Date.now() + 15_000;
  while (Date.now() < deadline) {
    const match = log().match(/http:\/\/[^\s]+\/\?launch=[0-9a-f]+/);
    if (match) return match[0];
    if (child.exitCode !== null) throw new Error(`server exited ${child.exitCode}\n${log()}`);
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error(`server printed no launch link\n${log()}`);
}

function stopChild(child) {
  return new Promise((resolve) => {
    if (child.exitCode !== null) {
      resolve();
      return;
    }
    const timer = setTimeout(() => {
      child.kill("SIGKILL");
      resolve();
    }, 4_000);
    child.once("exit", () => {
      clearTimeout(timer);
      resolve();
    });
    child.kill("SIGTERM");
  });
}

const screenshotGate = Symbol("screenshotGate");

// Review shots go through Page and Locator screenshot. Skip the ones aimed at
// .playwright-artifacts unless PLAYWRIGHT_SCREENSHOTS=1. Failure shots use another path.
function installScreenshotGate(page) {
  const prototypes = [Object.getPrototypeOf(page), Object.getPrototypeOf(page.locator("body"))];
  const restore = [];
  for (const proto of prototypes) {
    if (!proto || typeof proto.screenshot !== "function" || proto.screenshot[screenshotGate]) continue;
    const original = proto.screenshot;
    function gatedScreenshot(options, ...rest) {
      if (skipArtifactShot(options)) return Buffer.alloc(0);
      return original.call(this, options, ...rest);
    }
    gatedScreenshot[screenshotGate] = true;
    proto.screenshot = gatedScreenshot;
    restore.push([proto, original]);
  }
  return () => {
    for (const [proto, original] of restore) proto.screenshot = original;
  };
}

// A local `dqlrs web` session writes `.dqlrs-cache` into the source folder. That
// catalog is the saved table list, so Tables mode would show it instead of the
// tables this run just created.
function copyWorkspace(source, destination) {
  fs.cpSync(source, destination, {
    recursive: true,
    filter(src) {
      const relative = path.relative(source, src);
      return relative !== ".dqlrs-cache" && !relative.startsWith(`.dqlrs-cache${path.sep}`);
    },
  });
}

export const test = base.extend({
  // SAVE and LOAD resolve relative paths from the dqlrs process directory.
  // Tests that opt in get a temp directory so those files stay out of the repo.
  isolateCwd: [false, { option: true }],
  // Folder copied into the temp workspace the server opens. README screenshots use dqlrs-web/examples.
  workspaceSource: [fixtureRoot, { option: true }],
  // `dqlrs web --mcp` so /mcp shares the editor session.
  mcp: [false, { option: true }],
  // An MCP token from an earlier start: the server finds only its hash and cannot show the config.
  storedMcpToken: [null, { option: true }],
  // Keep the cache key behind the password form instead of a raw test key file.
  cacheLock: [false, { option: true }],
  // Hex of a password-wrapped cache key from an earlier start (needs cacheLock).
  storedCacheWrap: [null, { option: true }],
  // Hex of a readable 32-byte cache key an older version left (needs cacheLock).
  storedLegacyKey: [null, { option: true }],
  artifactShots: [async ({ page }, use) => {
    const restore = installScreenshotGate(page);
    try {
      await use();
    } finally {
      restore();
    }
  }, { auto: true }],
  themeInit: [async ({ page }, use, testInfo) => {
    if (testInfo.project.name === "dark") {
      await page.addInitScript(() => {
        try {
          if (!localStorage.getItem("dqlrs-web.theme")) {
            localStorage.setItem("dqlrs-web.theme", "dark");
          }
        } catch {
          /* storage is unavailable before a document exists */
        }
      });
    }
    await use();
  }, { auto: true }],
  app: async ({ isolateCwd, workspaceSource, mcp, storedMcpToken, cacheLock, storedCacheWrap, storedLegacyKey, context }, use) => {
    // The server reports paths under its canonical root, and macOS links /var to /private/var.
    const workspace = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "dqlrs-web-")));
    copyWorkspace(workspaceSource, workspace);
    const cwd = isolateCwd ? fs.mkdtempSync(path.join(os.tmpdir(), "dqlrs-web-cwd-")) : webRoot;
    // A config folder per server, so the MCP token's hash never touches the person's own.
    const configHome = fs.mkdtempSync(path.join(os.tmpdir(), "dqlrs-web-config-"));
    if (storedMcpToken) {
      fs.mkdirSync(path.join(configHome, "dqlrs"), { mode: 0o700 });
      const hash = createHash("sha256").update(storedMcpToken).digest("hex");
      fs.writeFileSync(path.join(configHome, "dqlrs", "mcp-token.sha256"), `${hash}\n`, { mode: 0o600 });
    }
    for (const [hex, name] of [[storedCacheWrap, "cache.key.wrap"], [storedLegacyKey, "cache.key"]]) {
      if (!hex) continue;
      fs.mkdirSync(path.join(configHome, "dqlrs"), { recursive: true, mode: 0o700 });
      fs.writeFileSync(path.join(configHome, "dqlrs", name), Buffer.from(hex, "hex"), { mode: 0o600 });
    }
    const port = await freePort();
    const binary = dqlrsBinary();
    if (!binary) {
      throw new Error("dqlrs was not found. Build rust-impl or set DQLRS_BIN.");
    }
    let chunks = [];
    const args = ["web", "--dir", workspace, "--listen", `127.0.0.1:${port}`, "-H", "localhost", "-p", "8000", "-r", "us-west-1"];
    if (mcp) args.push("--mcp");
    const baseURL = `http://127.0.0.1:${port}`;
    const tables = [];
    const log = () => Buffer.concat(chunks).toString("utf8");
    let child = null;
    // Start the server and redeem its launch link through the context, so every page in it
    // has the session cookie.
    const start = async () => {
      chunks = [];
      child = spawn(binary, args, {
        cwd,
        env: {
          ...process.env,
          AWS_ACCESS_KEY_ID: "fakeid",
          AWS_SECRET_ACCESS_KEY: "fakekey",
          AWS_REGION: "us-west-1",
          AWS_EC2_METADATA_DISABLED: "true",
          XDG_CONFIG_HOME: configHome,
          ...cacheKeyEnv(configHome, cacheLock),
        },
        stdio: ["ignore", "pipe", "pipe"],
      });
      child.stdout.on("data", (chunk) => chunks.push(chunk));
      child.stderr.on("data", (chunk) => chunks.push(chunk));
      await waitForServer(baseURL, child, log);
      const url = await waitForLaunchURL(child, log);
      const launched = await context.request.get(url, { maxRedirects: 0 });
      if (launched.status() !== 303) {
        throw new Error(`launch link answered ${launched.status()}\n${log()}`);
      }
      return url;
    };
    try {
      const launchURL = await start();
      await use({
        baseURL,
        // Already redeemed by the time a test runs: opening it again is refused.
        launchURL,
        // The server's config folder: its cache key and MCP token hash. CLI runs that read the
        // server's caches need it as XDG_CONFIG_HOME.
        configHome,
        workspace,
        cwd,
        binary,
        trackTable(name) {
          tables.push(name);
        },
        // Stop the server and start it again on the same port, workspace and config folder,
        // as a person would restart dqlrs web. Pages need a reload afterwards.
        async restart() {
          await stopChild(child);
          await start();
        },
        // Run a command with `dqlrs -c`, so the web server only learns of it by listing.
        command(text) {
          const result = runCommand(binary, text, configHome);
          if (result.status !== 0) {
            throw new Error(`dqlrs -c ${text} failed: ${result.stderr || result.stdout || result.error}`);
          }
          return result.stdout;
        },
      });
    } finally {
      for (const name of tables) dropTable(binary, name);
      if (child) await stopChild(child);
      fs.rmSync(workspace, { recursive: true, force: true });
      fs.rmSync(configHome, { recursive: true, force: true });
      if (isolateCwd) fs.rmSync(cwd, { recursive: true, force: true });
    }
  },
});

export { expect };
