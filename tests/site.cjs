// Run from repo root with playwright-core and its Chromium installed.
// Optional SHELL_EXE points to a local Chromium headless shell.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const { chromium } = require("playwright-core");

async function check() {
  const browser = await chromium.launch({ executablePath: process.env.SHELL_EXE });
  try {
    let page;
    const errors = [];

    const csp = fs.readFileSync("site/_headers", "utf8").match(/Content-Security-Policy: (.*)/)[1];
    for (const width of [320, 360, 480, 481, 640, 641, 768, 390, 1280]) {
      if (page) await page.close();
      page = await browser.newPage({ isMobile: width <= 768, locale: "en-US", viewport: { width, height: 740 } });
      page.setDefaultTimeout(4000);
      page.on("pageerror", error => errors.push(error.message));
      await page.route("**/*", route => {
        const url = new URL(route.request().url());
        if (url.origin !== "https://local.test" || !/^\/[\w.-]+$/.test(url.pathname)) return route.abort();
        return route.fulfill({ path: "site" + url.pathname, headers: { "Content-Security-Policy": csp } });
      });
      await page.goto("https://local.test/index.html");
      await page.evaluate(() => document.fonts.ready);


      for (const lang of ["en", "vi"]) {
        assert.equal(await page.locator("html").getAttribute("lang"), lang);
        assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), width);
        const issues = await page.evaluate(() => {
          const problems = [];
          for (const el of document.querySelectorAll("nav > *, .button, .play, .tab, .bars b, code, .commands button, h1, h2")) {
            const r = el.getBoundingClientRect();
            if (!r.width) continue;
            if (r.left < -1 || r.right > innerWidth + 1 || el.scrollWidth > el.clientWidth + 1)
              problems.push("clipped " + el.innerText);
            if (el.matches("code") && r.height > 2.5 * parseFloat(getComputedStyle(el).fontSize))
              problems.push("command exceeds two lines " + el.innerText);
          }
          const [app, chrome] = [...document.querySelectorAll(".bars i")].map(el => el.getBoundingClientRect().width);
          if (!(app > 0 && Math.abs(app / chrome - 90 / 735) < 0.005)) problems.push("incorrect memory comparison");
          return problems;
        });
        assert.deepEqual(issues, [], width + " " + lang + ": " + issues.join(", "));
        await page.locator("[data-toggle-lang]").click();
      }
    }
    const play = page.locator("[data-play]");
    await play.click();
    await page.locator("[data-close]").click();
    await page.locator("[data-toggle-lang]").click();
    assert.match(await page.locator(".deck").innerText(), /Đang phát/);
    await play.click();
    await page.evaluate(() => {
      const button = document.querySelector("[data-play]");
      button.click();
      button.click();
    });
    assert.match(await page.locator(".deck").innerText(), /không cần trình duyệt/);
    assert.deepEqual(errors, []);
    console.log("Layout, memory chart and demo checks passed");
  } finally {
    await browser.close();
  }
}
check();
