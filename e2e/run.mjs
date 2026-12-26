// Drives the real UI against the real backend, through the development bridge.
// Every database it touches is a throwaway server on this computer, started here and removed at the end.
//
//   yarn build && cargo build -p bakudb --features devbridge --example devbridge && yarn e2e
//   yarn e2e editing backup      runs only these steps
//
// BAKUDB_BROWSER         path of the browser, if Playwright's own is not installed
// BAKUDB_BROWSER_ENGINE  chromium (default) or webkit
// BAKUDB_SHOTS           folder for screenshots
// e2e/servers.mjs lists the variables for the database servers.
import assert from "node:assert/strict";
import { existsSync, mkdirSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import * as playwright from "playwright-core";
import { MYSQL, POSTGRES } from "./seed.mjs";
import * as servers from "./servers.mjs";

const { PASSWORD, read } = servers;
const shots = process.env.BAKUDB_SHOTS;
if (shots) mkdirSync(shots, { recursive: true });
const [pg, my, re, mo, app] = await Promise.all([servers.postgres(POSTGRES), servers.mysql(MYSQL), servers.redis(), servers.mongo(), servers.bridge()]);
const files = servers.temp();

const browser = await playwright[process.env.BAKUDB_BROWSER_ENGINE || "chromium"].launch({ executablePath: process.env.BAKUDB_BROWSER || undefined });
const page = await browser.newPage({ viewport: { width: 1360, height: 860 } });
page.setDefaultTimeout(10_000);
const problems = [];
// The bridge answers a failed command with status 400, which the browser logs. The UI handles those.
page.on("console", (m) => ["error", "warning"].includes(m.type()) && !m.text().includes("status of 400") && problems.push(m.text()));
page.on("pageerror", (e) => problems.push(e.stack ?? e.message));

const mac = process.platform === "darwin";
const press = (keys) => page.keyboard.press(keys.replaceAll("Mod", mac ? "Meta" : "Control"));
const button = (name, scope = page) => scope.getByRole("button", { name, exact: typeof name === "string" });
const dialog = page.getByRole("dialog");
const panel = page.locator('[role="tabpanel"]:not([inert])');
const tab = (name) => panel.getByRole("tab", { name: new RegExp(`^${name}`) });
const cell = (text) => panel.getByRole("gridcell", { name: text, exact: typeof text === "string" });
const see = (text, scope = page) => scope.getByText(text).first().waitFor();
const gone = (what) => what.waitFor({ state: "hidden" });
const pick = async (label, option, scope = panel) => {
  const box = scope.getByRole("combobox", { name: label, exact: true });
  await box.click();
  await page.getByRole("option", { name: option }).first().click();
  // The list gives the focus back a moment after it closes. A key pressed before that would open it again.
  await until(`${label} has the focus again`, () => box.evaluate((x) => x === document.activeElement));
};
let n = 0;
const shot = async (name) => shots && page.screenshot({ path: join(shots, `${String(++n).padStart(2, "0")}-${name}.png`) });
const until = async (what, test) => {
  for (let i = 0; i < 100; i++) {
    if (await test()) return;
    await page.waitForTimeout(50);
  }
  throw new Error(`This did not happen: ${what}`);
};
const invoke = async (command, args = {}) => {
  const r = await fetch(`${app.url}/invoke/${command}`, { method: "POST", headers: { "x-bakudb-bridge": "1" }, body: JSON.stringify(args) });
  const body = await r.json();
  if (!r.ok) throw new Error(`${command}: ${JSON.stringify(body)}`);
  return body;
};

const idOf = async (name) => (await invoke("profiles_list")).profiles.find((p) => p.profile.name === name).profile.id;

const open = async (section) => {
  const b = page.getByRole("navigation", { name: "Sections" }).getByRole("button", { name: section, exact: true });
  // Pressing the open section again closes the sidebar.
  if (!(await page.getByRole("complementary", { name: section }).count())) await b.click();
};
/** Walks down the explorer and returns the last node. */
const node = async (...path) => {
  await open("Database explorer");
  const item = (name, i) => page.getByRole("treeitem", { name: new RegExp(i ? `^${name}\\b` : `${name}$`) }).first();
  for (const [i, name] of path.slice(0, -1).entries()) {
    const at = item(name, i);
    await at.waitFor();
    if ((await at.getAttribute("aria-expanded")) !== "true") await at.click();
    await until(`${name} opens`, async () => (await at.getAttribute("aria-expanded")) === "true");
  }
  const last = item(path.at(-1), path.length - 1);
  await last.waitFor();
  return last;
};
const menu = async (on, item) => {
  await on.click({ button: "right" });
  await page.getByRole("menuitem", { name: item }).first().click();
};
const closeTabs = async () => {
  for (const strip of await page.getByRole("tablist", { name: /^Open tabs/ }).all()) {
    while (await strip.getByRole("tab").count()) {
      const left = await strip.getByRole("tab").count();
      await strip.getByRole("button", { name: /^Close/ }).first().click();
      await until("a tab closes", async () => (await strip.getByRole("tab").count()) < left || (await dialog.count()) > 0);
      if (await dialog.count()) await dialog.getByRole("button", { name: /^(Close|Discard|Roll back)/ }).last().click();
    }
  }
};
const connect = async (name) => {
  await open("Connections");
  await page.getByRole("complementary", { name: "Connections" }).getByText(name, { exact: true }).first().dblclick();
  await page.getByRole("treeitem", { name: new RegExp(`${name}$`) }).first().waitFor();
};
const editor = () => panel.locator(".monaco-editor").first();
const write = async (text, at = editor()) => {
  await at.waitFor();
  await at.click();
  await press("Mod+a");
  // Pasted, because typing would trigger completion and closing brackets.
  const isEditor = await at.evaluate((x) => x.classList.contains("monaco-editor"));
  if (!isEditor) return void (await at.fill(text));
  await page.evaluate((t) => {
    const data = new DataTransfer();
    data.setData("text/plain", t);
    document.activeElement.dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }));
  }, text);
  await page.keyboard.press("Escape");
};
/** Runs the text in the SQL tab that is open and waits for the end. */
const run = async (sql, keys = "Mod+Shift+Enter") => {
  await write(sql);
  await press(keys);
};
const finished = () => see(/^Finished in/, page.getByRole("contentinfo"));
const answer = (path) => app.pick(path);

const profile = (p) => ({
  id: "", name: "", engine: "postgres", host: "127.0.0.1", port: 0, socket: null, database: "", username: "", file: "", ssh: null, readOnly: false, connectTimeoutSecs: 10, queryTimeoutSecs: 0,
  maxConnections: 5, options: "", groupId: null, favorite: false, environment: "", notes: "", tls: { mode: "prefer", caFile: null, certFile: null, keyFile: null }, ...p,
});

const steps = {
  /** A new connection through the dialog, with a wrong password first */
  async connection() {
    if (!pg) return "skip";
    await button("New connection").first().click();
    const fill = async (o) => {
      for (const [l, v] of Object.entries(o)) await dialog.getByLabel(l, { exact: true }).fill(String(v));
    };
    await fill({ Name: "Shop", Host: "127.0.0.1", Port: pg.port, Database: "shop", User: "postgres", Password: "wrong" });
    await button("Test connection", dialog).click();
    await see(/password authentication failed/i, dialog);
    await fill({ Password: PASSWORD });
    await button("Test connection", dialog).click();
    await see("The connection works", dialog);
    await shot("connection");
    await button("Save and connect", dialog).click();
    await gone(dialog);
    // Connecting opens the explorer.
    await page.getByRole("complementary", { name: "Database explorer" }).waitFor();
    await node("Shop", "shop", "public", "Tables", "customers");
    await shot("explorer");
    // The password is in no file of the app.
    const all = (dir) => readdirSync(dir).flatMap((f) => (statSync(join(dir, f)).isDirectory() ? all(join(dir, f)) : [join(dir, f)]));
    for (const f of all(app.dir)) assert(!readFileSync(f).includes(PASSWORD), `${f} contains the password`);
  },

  async query() {
    if (!pg) return "skip";
    await press("Mod+t");
    await run("select c.name, count(*) as n from customers c join orders o on o.customer_id = c.id group by 1 order by 2 desc, c.name limit 3;\nselect 12345678901234567890.12345::numeric as big, null as nothing, 'a;b' as text;");
    await finished();
    await tab("Result 1").click();
    await cell("Customer 101").waitFor();
    await tab("Result 2").click();
    await cell("12345678901234567890.12345").waitFor();
    await cell("a;b").waitFor();
    await shot("query");
    // Only the statement at the cursor
    await write("select 'first' as v;\nselect 'second' as v;");
    await press("Mod+Enter");
    await cell("second").waitFor();
    assert.equal(await cell("first").count(), 0);
    // An error is marked in the text and shown with its code.
    await run("select nope from customers;");
    await see(/column "nope" does not exist/, panel);
    await panel.locator(".squiggly-error").first().waitFor();
    await page.keyboard.press("End");
    await page.keyboard.insertText(" ");
    await until("the mark disappears", async () => (await panel.locator(".squiggly-error").count()) === 0);
    // Parameters are asked for and sent as values.
    await run("select name from customers where id = :id and name <> :other;", "Mod+Enter");
    await dialog.getByRole("textbox").nth(0).fill("7");
    await dialog.getByRole("textbox").nth(1).fill("x' or '1'='1");
    await dialog.getByRole("button").last().click();
    await cell("Customer 7").waitFor();
    // Cancel
    await run("select pg_sleep(60);", "Mod+Enter");
    await see(/^Running/, page.getByRole("contentinfo"));
    await press("Mod+.");
    // Not in the panel, where the Cancel button has the same word. A statement that still runs keeps the next one from starting.
    await see(/^Cancelled/, page.getByRole("contentinfo"));
    // Limits are visible.
    await run("select * from generate_series(1, 100000) g;", "Mod+Enter");
    await see(/more rows|first [\d,]+ rows/i, panel);
    await shot("limited");
  },

  async completion() {
    if (!pg) return "skip";
    await press("Mod+t");
    await editor().click();
    await page.keyboard.type("select * from custo", { delay: 30 });
    await panel.locator(".suggest-widget").getByText("customers").first().waitFor();
    await page.keyboard.press("Enter");
    await page.keyboard.type(" c where c.ema", { delay: 30 });
    await panel.locator(".suggest-widget").getByText("email").first().waitFor();
    await page.keyboard.press("Enter");
    await page.keyboard.type(" is null", { delay: 10 });
    await press("Escape");
    await press("Mod+Enter");
    await cell("Customer 3").waitFor();
  },

  async plan() {
    if (!pg) return "skip";
    await press("Mod+t");
    await write("select * from orders where customer_id = 5;");
    await press("Mod+e");
    await see("Estimates of the query planner. The statement was not run.", panel);
    assert.equal(await panel.getByText("Measured", { exact: true }).count(), 0);
    // Measuring a statement that writes needs consent and leaves nothing behind.
    const before = pg.psql("shop", "select count(*) from log_lines");
    await write("delete from log_lines;");
    await button(/run options|more ways/i, panel).or(panel.getByRole("button", { name: "Run", exact: true }).locator("xpath=following-sibling::button")).first().click();
    await page.getByRole("menuitem", { name: /measure/i }).click();
    await dialog.waitFor();
    await dialog.getByRole("button").last().click();
    await see("Measured", panel);
    assert.equal(pg.psql("shop", "select count(*) from log_lines"), before);
    await shot("plan");
  },

  async transactions() {
    if (!pg) return "skip";
    await press("Mod+t");
    await write("update customers set name = 'In transaction' where id = 9;");
    await button("Begin", panel).click();
    await page.getByRole("menuitem", { name: "Begin transaction" }).click();
    await see(/^Transaction open/, panel);
    await press("Mod+Shift+Enter");
    await see("1 row updated", panel);
    const name = () => pg.psql("shop", "select name from customers where id = 9").trim();
    assert.equal(name(), "Customer 9");
    // An open transaction is not closed without a question.
    await button(/^Close Query/).last().click();
    await dialog.waitFor();
    await button("Cancel", dialog).click();
    await shot("transaction");
    await button("Roll back", panel).click();
    await gone(panel.getByText(/^Transaction open/));
    assert.equal(name(), "Customer 9");
    await button("Begin", panel).click();
    await page.getByRole("menuitem", { name: "Begin transaction" }).click();
    await see(/^Transaction open/, panel);
    await press("Mod+Shift+Enter");
    await see("1 row updated", panel);
    await button("Commit", panel).click();
    await gone(panel.getByText(/^Transaction open/));
    assert.equal(name(), "In transaction");
    // A failed statement leaves a transaction that can only be rolled back.
    await button("Begin", panel).click();
    await page.getByRole("menuitem", { name: "Begin transaction" }).click();
    await see(/^Transaction open/, panel);
    await run("select 1/0;");
    await see("Transaction failed, roll back", panel);
    await button("Roll back", panel).click();
    // Statements that delete everything ask first.
    await run("delete from log_lines;");
    await see("no WHERE clause", dialog);
    await button("Cancel", dialog).click();
    assert.equal(pg.psql("shop", "select count(*) from log_lines").trim(), "20");
  },

  async editing() {
    if (!pg) return "skip";
    await (await node("Shop", "shop", "public", "Tables", "customers")).dblclick();
    await cell("Customer 2").dblclick();
    await press("Mod+a");
    await page.keyboard.type("It's changed");
    await page.keyboard.press("Enter");
    await cell("Customer 4").click();
    await button("Delete selected rows", panel).click();
    await cell("Customer 6").click();
    await button("Duplicate selected rows", panel).click();
    await cell("c6@example.com").first().dblclick();
    await press("Mod+a");
    await page.keyboard.type("new@example.com");
    await page.keyboard.press("Enter");
    await see("3 changes not committed", panel);
    assert.equal(pg.psql("shop", "select count(*) from customers").trim(), "250");
    await button("Preview SQL", panel).click();
    await see(`UPDATE "public"."customers" SET "name" = 'It''s changed' WHERE "id" = '2'`, dialog);
    await shot("editing");
    await button("Close", dialog).first().click();
    await press("Mod+s");
    await dialog.getByRole("button", { name: "Commit" }).click();
    await gone(panel.getByText(/not committed$/));
    assert.equal(pg.psql("shop", "select name from customers where id = 2; select count(*) from customers where id = 4; select name from customers where email = 'new@example.com'").trim(), "It's changed\n0\nCustomer 6");

    // Somebody else changes the same value: nothing is overwritten.
    await cell("Customer 8").dblclick();
    await press("Mod+a");
    await page.keyboard.type("Mine");
    await page.keyboard.press("Enter");
    pg.psql("shop", "update customers set name = 'Theirs' where id = 8");
    await button("Commit", panel).click();
    await see(/Nothing was saved\. Your changes are still here\./, panel);
    await shot("conflict");
    assert.equal(pg.psql("shop", "select name from customers where id = 8").trim(), "Theirs");
    await button("Discard", panel).click();

    // A broken rule is reported with the name of the constraint, and nothing is kept.
    await button("Refresh", panel).click();
    await cell("Customer 10").dblclick();
    await page.keyboard.press("Escape");
    await cell("c10@example.com").dblclick();
    await press("Mod+a");
    await page.keyboard.type("c11@example.com");
    await page.keyboard.press("Enter");
    await button("Commit", panel).click();
    await see(/customers_email_key/, panel);
    await button("Discard", panel).click();

    // Without a key, rows cannot be told apart.
    await (await node("Shop", "shop", "public", "Tables", "log_lines")).dblclick();
    await cell("line 1").dblclick();
    assert.equal(await panel.getByRole("textbox", { name: /^Edit/ }).count(), 0);
    await see(/no primary key|cannot be identified|no key/i, panel);
  },

  async filters() {
    if (!pg) return "skip";
    await (await node("Shop", "shop", "public", "Tables", "orders")).dblclick();
    await cell("1").first().waitFor();
    await button("Count rows", panel).click();
    await see(/^of \d+$/, panel);
    await button(/^Filter/, panel).click();
    await pick("Column", "status");
    await panel.getByRole("textbox", { name: "Value" }).fill("paid");
    await page.keyboard.press("Enter");
    await until("only paid orders are listed", async () => (await cell("paid").count()) > 3 && (await cell("shipped").count()) === 0);
    // The foreign key leads to the customer.
    await panel.getByRole("gridcell").nth(1).click();
    await panel.getByRole("button", { name: /customers/ }).first().click();
    await until("the customer opens", async () => (await cell(/@example.com/).count()) === 1);
    await shot("related");
  },

  async schema() {
    if (!pg) return "skip";
    await menu(await node("Shop", "shop", "public"), "New table…");
    await dialog.getByLabel("Name", { exact: true }).fill("Odd name");
    await dialog.getByRole("textbox", { name: "Name of column 1" }).fill("id");
    await button("Add column", dialog).click();
    await dialog.getByRole("textbox", { name: "Name of column 2" }).fill('say "hi"');
    await button("Preview SQL", dialog).click();
    await see('CREATE TABLE "public"."Odd name"', dialog.last());
    await button("Dry run", dialog.last()).click();
    await see(/^The dry run succeeded/, dialog.last());
    const there = () => pg.psql("shop", "select string_agg(attname, '|' order by attnum) from pg_attribute where attrelid = to_regclass('public.\"Odd name\"') and attnum > 0").trim();
    assert.equal(there(), "");
    await shot("table-preview");
    await button("Run", dialog.last()).click();
    await until("the table exists", () => there() === 'id|say "hi"');
    await gone(dialog);
    // A column is added, then the table is dropped, which has to be confirmed by typing its name.
    await (await node("Shop", "shop", "public", "Tables", "Odd name")).dblclick();
    await tab("Structure").click();
    await button("Add column", panel).click();
    await dialog.getByLabel("Name", { exact: true }).fill("extra");
    await dialog.getByLabel("Type", { exact: true }).fill("integer");
    await button("Preview SQL", dialog).click();
    await button("Run", dialog.last()).click();
    await until("the column exists", () => there() === 'id|say "hi"|extra');
    await gone(dialog);
    await panel.getByRole("cell", { name: "extra", exact: true }).waitFor();
    await menu(await node("Shop", "shop", "public", "Tables", "Odd name"), /^Drop/);
    const go = button("Run", dialog);
    await go.waitFor();
    assert(await go.isDisabled());
    await dialog.getByRole("textbox").fill("Odd name");
    await go.click();
    await until("the table is gone", () => there() === "");
  },

  async files() {
    if (!pg) return "skip";
    // Export a table, then import a file with a row that the table refuses.
    const csv = join(files, "customers.csv");
    await (await node("Shop", "shop", "public", "Tables", "customers")).dblclick();
    await cell("Customer 1").waitFor();
    await button("Export", panel).click();
    const item = page.getByRole("menuitem").first();
    if (await item.waitFor({ timeout: 700 }).then(() => true, () => false)) await item.click();
    await dialog.waitFor();
    await answer(csv);
    await button("Choose file and export", dialog).click();
    await until("the file is complete", () => existsSync(csv) && read(csv).trimEnd().split("\n").length > 200);
    assert.match(read(csv), /^id,name,email,vip,profile,tags,created_at/);
    await shot("export");
    await dialog.getByRole("button", { name: "Close" }).first().click();
    await gone(dialog);

    const reviews = join(files, "reviews.csv");
    writeFileSync(reviews, "stars;body\n5;good; \n4;\"two\nlines\"\nmany;bad number\n1;last\n");
    writeFileSync(reviews, 'stars;body\n5;good\n4;"two\nlines"\nmany;bad number\n1;last\n');
    const bodies = () => pg.psql("shop", "select string_agg(body, '|' order by id) from reviews").trim();
    await (await node("Shop", "shop", "public", "Tables", "reviews")).dblclick();
    await answer(reviews);
    await button("Import", panel).click();
    await see("Import into reviews", dialog);
    await shot("import");
    await button(/^Import/, dialog).last().click();
    await see(/many/, dialog);
    assert.equal(bodies(), "");
    await button("Back to the settings", dialog).click();
    await pick("If a row is refused", /^Leave the row out/, dialog);
    await button(/^Import/, dialog).last().click();
    await until("three rows are imported", () => bodies() === "good|two\nlines|last");
    await shot("imported");
    await dialog.getByRole("button", { name: "Close" }).first().click();
  },

  async backup() {
    if (!pg) return "skip";
    await press("Mod+,");
    await tab("Tools").click();
    await answer(pg.bin);
    await button(/^Choose/, panel).first().click();
    await see(pg.bin, panel);
    const file = join(files, "shop.dump");
    await menu(await node("Shop", "shop"), "Back up or restore");
    await answer(file);
    await button("Back up", panel).last().click();
    await see("Backup finished", panel);
    assert(statSync(file).size > 1000);
    await shot("backup");
    // Restoring asks for the name of the destination.
    await menu(await node("Shop", "restored"), "Back up or restore");
    await tab("Restore").click();
    await answer(file);
    await button("Choose file", panel).click();
    const go = button("Restore", panel);
    await go.waitFor();
    assert(await go.isDisabled());
    await panel.getByRole("textbox").last().fill("restored");
    await shot("restore");
    await go.click();
    await until("everything is restored", () => pg.psql("restored", "select to_regclass('public.orders') is not null").trim() === "t" && pg.psql("restored", "select count(*) from orders").trim() === pg.psql("shop", "select count(*) from orders").trim());
    await tab("History").click();
    await panel.getByRole("cell", { name: /shop\.dump/ }).first().waitFor();
  },

  async compare() {
    if (!pg) return "skip";
    pg.psql("staging", "create table customers (id bigint primary key, name varchar(20), old text); create table leftover (id int)");
    await menu(await node("Shop", "shop", "public"), "Compare with…");
    await pick("Target: connection", "Shop");
    await pick("Target: database", "staging");
    await button("Compare", panel).click();
    await see(/^All differences/, panel);
    await shot("compare");
    await tab("Migration steps").click();
    await see("Destructive", panel);
    await tab("Script").click();
    await shot("migration");
    // Nothing was changed by comparing.
    assert.equal(pg.psql("staging", "select count(*) from pg_class where relname = 'leftover'").trim(), "1");
    await button("Review and run", panel).click();
    const go = button("Run", dialog);
    await go.waitFor();
    assert(await go.isDisabled());
    await dialog.getByRole("textbox").fill("public");
    await go.click();
    await see("No differences found", panel);
    assert.equal(pg.psql("staging", "select count(*) from pg_class where relname = 'leftover'").trim(), "0");
  },

  async diagram() {
    if (!pg) return "skip";
    await menu(await node("Shop", "shop", "public"), "Diagram");
    const tables = panel.locator(".react-flow__node");
    await tables.first().waitFor();
    const links = panel.locator(".react-flow__edge");
    await until("three foreign keys are drawn", async () => (await links.count()) === 3);
    await button(/^Guesses/, panel).click();
    await until("two guesses are added", async () => (await links.count()) === 5);
    const box = tables.filter({ hasText: "log_lines" });
    const from = await box.boundingBox();
    await page.mouse.move(from.x + 40, from.y + 10);
    await page.mouse.down();
    await page.mouse.move(from.x + 140, from.y + 90, { steps: 5 });
    await page.mouse.up();
    const to = await box.boundingBox();
    assert(to.x > from.x + 60, "the table moved");
    const image = join(files, "diagram.svg");
    await answer(image);
    await button("Save image", panel).click();
    await page.getByRole("menuitem", { name: "SVG image" }).click();
    await until("the image is saved", () => existsSync(image) && read(image).endsWith("</svg>"));
    assert.match(read(image), /customers/);
    await shot("diagram");
    await page.waitForTimeout(700);
    await closeTabs();
    // The layout was kept.
    await menu(await node("Shop", "shop", "public"), "Diagram");
    await box.waitFor();
    const kept = Object.values((await invoke("diagram_get", { id: await idOf("Shop"), database: "shop", schema: "public" })).positions);
    assert(kept.length > 0);
  },

  async roles() {
    if (!pg) return "skip";
    await menu(await node("Shop", "shop"), "Users and roles");
    await button("New role", panel).click();
    await dialog.getByLabel("Name", { exact: true }).fill("read only");
    await dialog.getByRole("button").last().click();
    await see('CREATE ROLE "read only"', dialog.last());
    await button("Run", dialog.last()).click();
    await panel.getByText("read only", { exact: true }).first().click();
    await button("Grant", panel).click();
    await pick("Table or view", "orders", dialog);
    await dialog.getByRole("checkbox", { name: "SELECT" }).click();
    await dialog.getByRole("button").last().click();
    await see(/GRANT SELECT ON/, dialog.last());
    await button("Run", dialog.last()).click();
    await until("the privilege exists", () => pg.psql("shop", "select has_table_privilege('read only', 'orders', 'select')").trim() === "t");
    await gone(dialog);
    await shot("roles");
    // A password is sent hashed, and never shown.
    await button("Set password", panel).click();
    await dialog.getByLabel("New password").fill("very-secret-1");
    await dialog.getByLabel("Repeat it").fill("very-secret-1");
    await dialog.getByRole("button").last().click();
    await gone(dialog);
    await until("the password is set", () => pg.psql("postgres", "select rolpassword like 'SCRAM%' from pg_authid where rolname = 'read only'").trim() === "t");
  },

  async monitor() {
    if (!pg) return "skip";
    await menu(await node("Shop", "shop"), "Monitor");
    await see("Active connections", panel);
    await panel.locator(".recharts-surface").first().waitFor();
    for (const [name, text] of [["Sessions", /bakudb/i], ["Slow queries", /pg_stat_statements/], ["Tables", "customers"]]) {
      await tab(name).click();
      await see(text, panel);
    }
    await tab("Replication").click();
    await shot("monitor");
  },

  /** Or MariaDB */
  async mysql() {
    if (!my) return "skip";
    await invoke("profile_save", { profile: profile({ name: "Books", engine: my.engine, port: my.port, database: "shop", username: "root" }), password: PASSWORD, sshSecret: null });
    await page.reload();
    await connect("Books");
    await closeTabs();
    await (await node("Books", "shop", "Tables", "books")).dblclick();
    await cell("Khamsa").dblclick();
    await press("Mod+a");
    await page.keyboard.type("Xəmsə");
    await page.keyboard.press("Enter");
    await button("Commit", panel).click();
    await gone(panel.getByText(/not committed$/));
    await press("Mod+t");
    await run("select b.title, a.name from books b join authors a on a.id = b.author_id order by b.id;\nshow variables like 'version%';");
    await tab("Result 1").click();
    await cell("Xəmsə").waitFor();
    await cell("Nizami").waitFor();
    await write("select * from books where author_id = 1;");
    await press("Mod+e");
    await see("Estimated", panel);
    await shot("mysql");
  },

  async sqlite() {
    const file = join(files, "notes.sqlite");
    writeFileSync(file, "");
    await invoke("profile_save", { profile: profile({ name: "Notes", engine: "sqlite", file, tls: { mode: "disable", caFile: null, certFile: null, keyFile: null } }), password: null, sshSecret: null });
    await page.reload();
    await connect("Notes");
    await closeTabs();
    await press("Mod+t");
    await run("create table notes (id integer primary key, body text not null, at text);\ninsert into notes (body) values ('one'), ('two;three');\nselect * from notes;");
    await cell("two;three").waitFor();
    await (await node("Notes", "Tables", "notes")).dblclick();
    await button("Add row", panel).click();
    await panel.getByRole("gridcell").nth(1).dblclick();
    await page.keyboard.type("typed");
    await page.keyboard.press("Enter");
    await button("Commit", panel).click();
    await gone(panel.getByText(/not committed$/));
    await cell("typed").waitFor();
    await cell("3").waitFor();
    await shot("sqlite");
    const copy = join(files, "copy.sqlite");
    await menu(page.getByRole("treeitem", { name: /Notes$/ }).first(), "Back up or restore");
    await answer(copy);
    await button("Back up", panel).last().click();
    await see("Backup finished", panel);
    assert.equal(readFileSync(copy).subarray(0, 15).toString(), "SQLite format 3");
  },

  async redis() {
    if (!re) return "skip";
    await invoke("profile_save", { profile: profile({ name: "Cache", engine: "redis", port: re.port, database: "0" }), password: PASSWORD, sshSecret: null });
    await page.reload();
    await connect("Cache");
    await button("New key", panel).click();
    await dialog.getByLabel("Key", { exact: true }).fill("user:1");
    await pick("Type", /hash/i, dialog);
    await dialog.getByLabel("Expires after").fill("15m");
    await dialog.getByLabel("Field", { exact: true }).fill("name");
    await dialog.getByLabel("Value", { exact: true }).fill("Ann");
    await dialog.getByRole("button").last().click();
    await gone(dialog);
    await panel.getByRole("option", { name: /user:1/ }).click();
    await see("Ann", panel);
    await see(/^Expires in 14 min|^Expires in 15 min/, panel);
    await tab("Console").click();
    await page.getByRole("textbox", { name: "Command" }).fill("HGET user:1 name");
    await page.keyboard.press("Enter");
    await panel.getByRole("log").getByText(/Ann/).waitFor();
    // Dangerous commands ask first.
    await page.getByRole("textbox", { name: "Command" }).fill("FLUSHALL");
    await page.keyboard.press("Enter");
    await see("Run this command?", dialog);
    await button("Cancel", dialog).click();
    await shot("redis");
    await tab("Keys").click();
    await button("Delete key", panel).click();
    await dialog.getByRole("button").last().click();
    await until("the key is gone", async () => (await panel.getByRole("option", { name: /user:1/ }).count()) === 0);
  },

  async mongo() {
    if (!mo) return "skip";
    await invoke("profile_save", { profile: profile({ name: "Events", engine: "mongodb", port: mo.port, tls: { mode: "disable", caFile: null, certFile: null, keyFile: null } }), password: null, sshSecret: null });
    await page.reload();
    await connect("Events");
    const id = await idOf("Events");
    await invoke("mongo_change", { id, db: "web", collection: "visits", change: { op: "insert", text: '[{"name":"Ann","price":{"$numberDecimal":"1.10"},"at":{"$date":"2026-01-01T00:00:00Z"}},{"name":"Bob","age":4}]' } });
    await button("Refresh", page.getByRole("complementary", { name: "Database explorer" })).click();
    await (await node("Events", "web", "visits")).dblclick();
    await see(/"Ann"/, panel);
    await write('{"name": "Ann"}', panel.getByRole("textbox", { name: "Filter" }));
    await button("Find", panel).click();
    await until("only one document is listed", async () => (await panel.getByText(/"Bob"/).count()) === 0);
    await button("Edit document", panel).first().click();
    const text = dialog.locator(".monaco-editor").first();
    await text.waitFor();
    const old = JSON.parse((await panel.locator("pre").first().innerText()).trim());
    await write(JSON.stringify({ ...old, name: "Anna" }), text);
    await dialog.getByRole("button").last().click();
    await gone(dialog);
    const found = await invoke("mongo_find", { id, db: "web", collection: "visits", find: { filter: '{"name":"Anna"}', sort: "", projection: "", skip: 0, limit: 10 }, op: "x" });
    // Types survive the round trip.
    const doc = JSON.parse(found.docs[0]);
    assert.deepEqual([doc.price, doc.at, doc._id], [{ $numberDecimal: "1.10" }, { $date: "2026-01-01T00:00:00Z" }, old._id]);
    await shot("mongo");
  },

  /** A read-only profile refuses to write, whatever the statement looks like. */
  async readOnly() {
    if (!pg) return "skip";
    await invoke("profile_save", { profile: profile({ name: "Look only", port: pg.port, database: "shop", username: "postgres", readOnly: true }), password: PASSWORD, sshSecret: null });
    await page.reload();
    await connect("Look only");
    await closeTabs();
    await press("Mod+t");
    await run("with x as (delete from log_lines returning 1) select count(*) from x;");
    await see(/read-only/i, panel);
    assert.equal(pg.psql("shop", "select count(*) from log_lines").trim(), "20");
    await (await node("Look only", "shop", "public", "Tables", "products")).dblclick();
    await cell("Product 1").dblclick();
    assert.equal(await panel.getByRole("textbox", { name: /^Edit/ }).count(), 0);
    await see("Read-only connection", panel);
  },

  /** What is kept on this computer, and what is not */
  async kept() {
    if (!pg) return "skip";
    await connect("Shop");
    await closeTabs();
    await press("Mod+t");
    await run("select 'remember me' as v;");
    await cell("remember me").waitFor();
    await press("Mod+s");
    await dialog.getByRole("textbox").fill("Reports / Remember");
    await dialog.getByRole("button").last().click();
    await gone(dialog);
    await open("Saved queries");
    await see("Remember", page.getByRole("complementary", { name: "Saved queries" }));
    await open("Query history");
    await see(/remember me/, page.getByRole("complementary", { name: "Query history" }));
    // With history off, nothing is added.
    await press("Mod+,");
    await tab("History and privacy").click();
    await panel.getByRole("switch").first().click();
    await press("Mod+t");
    await run("select 'forget me' as v;");
    await cell("forget me").waitFor();
    assert.equal(await page.getByRole("complementary", { name: "Query history" }).getByText(/forget me/).count(), 0);
    await press("Mod+,");
    await tab("General").click();
    await pick("Theme", "Dark");
    await until("the dark theme is on", () => page.evaluate(() => document.documentElement.classList.contains("dark")));
    await page.waitForTimeout(800);
    await page.reload();
    await until("the dark theme is kept", () => page.evaluate(() => document.documentElement.classList.contains("dark")));
    await page.getByRole("tablist", { name: "Open tabs", exact: true }).getByRole("tab", { name: /Remember/ }).click();
    await panel.locator(".view-lines").getByText(/remember/).first().waitFor();
    // The rows of a result are not stored.
    assert.equal(await cell("remember me").count(), 0);
    await shot("kept");
  },
};

const wanted = process.argv.slice(2);
const unknown = wanted.filter((s) => !steps[s]);
if (unknown.length) {
  console.log(`There is no step named ${unknown.join(", ")}. The steps are ${Object.keys(steps).join(", ")}.`);
  process.exit(2);
}
const names = Object.keys(steps).filter((s) => !wanted.length || wanted.includes(s) || s === "connection");
await page.goto(app.url);
await see("BakuDB");
let failed = 0;
for (const name of names) {
  const started = Date.now();
  try {
    if (name !== "connection") {
      await closeTabs();
      await page.mouse.move(0, 0);
    }
    const result = await steps[name]();
    if (problems.length) throw new Error(`The browser reported:\n${problems.splice(0).join("\n")}`);
    console.log(result === "skip" ? `  -     ${name} (no server)` : `  ok    ${name} (${((Date.now() - started) / 1000).toFixed(1)} s)`);
  } catch (e) {
    failed++;
    console.log(`  FAIL  ${name}\n${(e.stack ?? String(e)).slice(0, 1800)}`);
    if (shots) await page.screenshot({ path: join(shots, `failed-${name}.png`) });
    if (name === "connection") break;
    for (let i = 0; i < 3 && (await dialog.count()); i++) await page.keyboard.press("Escape");
    problems.length = 0;
  }
}
await browser.close();
console.log(failed ? `${failed} of ${names.length} steps failed` : `${names.length} steps passed`);
process.exit(failed ? 1 : 0);
