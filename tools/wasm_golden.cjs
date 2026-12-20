"use strict";
// Checks the pinned bench checksums (crates/orr_wasm_bench/tests/checksums.rs) on
// wasm32-unknown-unknown in headless Chromium: the browser build must give the same bits as the
// native, wasip1 and aarch64 builds. Runs the bench page in `?golden=` mode (fixed iteration
// counts from a fresh state, like `run_fresh`). Needs the package from tools/check_wasm_golden.sh.
// Exit 0 all equal, 1 mismatch or error, 2 skipped (no Playwright / no package).
// Env: CHROMIUM, CHROMIUM_FLAGS, NODE_PATH (see tools/webtransport/lib.cjs).

const fs = require("fs");
const path = require("path");
const lib = require("./webtransport/lib.cjs");

function readGolden(root) {
  const src = fs.readFileSync(path.join(root, "crates", "orr_wasm_bench", "tests", "checksums.rs"), "utf8");
  const body = src.slice(src.indexOf("const GOLDEN"), src.indexOf("];", src.indexOf("const GOLDEN")));
  const rows = [...body.matchAll(/\("([a-z0-9_]+)",\s*(\d+),\s*0x([0-9a-f]{16})\)/g)].map((m) => ({ name: m[1], iters: Number(m[2]), want: m[3] }));
  if (rows.length === 0) throw new Error("no GOLDEN rows found in checksums.rs");
  return rows;
}

(async () => {
  const root = lib.repoRoot();
  const golden = readGolden(root);
  const pw = lib.loadPlaywright();
  if (!pw) { console.log("SKIP: playwright not found"); process.exit(lib.unavailableExitCode()); }
  const web = path.join(root, "crates", "orr_wasm_bench", "web");
  if (!fs.existsSync(path.join(web, "pkg", "orr_wasm_bench.js"))) { console.log("SKIP: build the package first (tools/check_wasm_golden.sh)"); process.exit(lib.unavailableExitCode()); }
  const { server, port } = await lib.serveStatic(web);
  const browser = await pw.chromium.launch(lib.chromiumOptions());
  let code = 1;
  try {
    const page = await browser.newPage();
    const errors = [];
    page.on("pageerror", (e) => errors.push(String(e)));
    const q = new URLSearchParams({ golden: golden.map((g) => `${g.name}:${g.iters}`).join(",") });
    await page.goto(`http://127.0.0.1:${port}/index.html?${q}`);
    let got = null;
    for (const end = Date.now() + 10 * 60 * 1000; !got && errors.length === 0 && Date.now() < end;) {
      await new Promise((r) => setTimeout(r, 200));
      got = await page.evaluate(() => window.goldenResults || null);
    }
    if (!got) throw new Error(`page failed: ${errors.join("; ")}`);
    console.log("TARGET chromium " + browser.version());
    const bad = [];
    for (const g of golden) {
      const r = got.find((x) => x.name === g.name);
      const have = r ? r.checksum : null;
      const ok = have === g.want;
      console.log(`${ok ? "ok  " : "FAIL"} ${g.name} ${g.iters} want ${g.want} got ${have}`);
      if (!ok) bad.push(g.name);
    }
    if (errors.length) { console.log("page errors: " + errors.join("; ")); bad.push("pageerror"); }
    console.log(bad.length ? `FAILED: ${bad.join(", ")}` : `PASS: ${golden.length} checksums equal`);
    code = bad.length ? 1 : 0;
  } catch (e) {
    console.error(e);
  } finally {
    await browser.close();
    server.close();
  }
  process.exit(code);
})();
