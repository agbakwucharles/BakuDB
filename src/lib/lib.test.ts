import { describe as group, expect, it } from "vitest";
import { customers, orders, page, reviews } from "@/test/samples";
import { compareCells, copyText, display, hexDump, localDate, parseTsv, prettyJson } from "./cells";
import { around, references, suggest, tokens, type Known } from "./complete";
import { arrange, guesses, links, place, startHidden, toSvg } from "./diagram";
import { bytes, duration, metric } from "./format";
import { copyRow, nothing, overlay, pendingCount, problem, setCell, setNew, toChanges, toggleDelete } from "./pending";
import { eventKeys, isUsable, normal, shortcutMap } from "./shortcuts";
import { ident, literal, qualified, quote } from "./sql";

const cols = page.columns;

group("SQL text", () => {
  it("quotes names the way each engine wants it", () => {
    expect(quote("postgres", 'we"ird')).toBe('"we""ird"');
    expect(quote("mysql", "we`ird")).toBe("`we``ird`");
    expect(ident("postgres", "orders")).toBe("orders");
    expect(ident("postgres", "Orders")).toBe('"Orders"');
    expect(ident("sqlite", "Orders")).toBe("Orders");
    expect(ident("postgres", "select")).toBe('"select"');
    expect(qualified("sqlite", "main", "t")).toBe("t");
    expect(qualified("postgres", "my schema", "t")).toBe('"my schema".t');
  });
  it("writes values that cannot end the text early", () => {
    expect(literal("postgres", "it's", "text")).toBe("'it''s'");
    expect(literal("mysql", "a\\' or 1=1", "text")).toBe("'a\\\\'' or 1=1'");
    expect(literal("postgres", "1; drop table x", "number")).toBe("'1; drop table x'");
    expect(literal("postgres", "12345678901234567890.10", "number")).toBe("12345678901234567890.10");
    expect(literal("postgres", { b: "ff", n: 1 }, "binary")).toBe("'\\xff'");
    expect(literal("mysql", { b: "ff", n: 1 }, "binary")).toBe("X'ff'");
  });
});

group("cells", () => {
  it("compares long numbers exactly", () => {
    expect(compareCells("9007199254740993", "9007199254740992", "number")).toBe(1);
    expect(compareCells("9", "10", "number")).toBeLessThan(0);
    expect(compareCells("9", "10", "text")).toBeGreaterThan(0);
  });
  it("shows line breaks, binary data and dates", () => {
    expect(display("a\nb", "text", "iso")).toBe("a ⏎ b");
    expect(display({ b: "00ff", n: 2 }, "binary", "iso")).toBe("0x00ff");
    // The zone is kept and the clock time does not move.
    expect(localDate("2026-01-02 03:04:05+04")).toMatch(/3:04:05.*\+04$/);
    expect(localDate("infinity")).toBe("infinity");
  });
  it("indents JSON without touching numbers", () => {
    expect(prettyJson('{"a":12345678901234567890,"b":[],"c":[1,"x,{"]}')).toBe('{\n  "a": 12345678901234567890,\n  "b": [],\n  "c": [\n    1,\n    "x,{"\n  ]\n}');
    expect(prettyJson("nope")).toBeNull();
  });
  it("copies in several formats", () => {
    const rows = [["1", "a,b", null], ["2", null, { b: "ff", n: 1 }]];
    expect(copyText(rows, cols, "csv")).toBe('id,name,photo\n1,"a,b",\n2,,0xff');
    expect(copyText(rows, cols, "json")).toContain('{"id": 1, "name": "a,b", "photo": null}');
    expect(copyText(rows, cols, "insert", { engine: "postgres", schema: "s", table: "t" })).toContain(`INSERT INTO s.t ("id", "name", "photo") VALUES (1, 'a,b', NULL);`);
    expect(copyText([["1"], ["1"], ["2"]], [cols[0]!], "in")).toBe("(1, 2)");
  });
  it("reads what a spreadsheet copies", () => {
    expect(parseTsv('a\t"b\nc"\r\n"say ""x"""\t\r\n')).toEqual([["a", "b\nc"], ['say "x"', ""]]);
  });
  it("shows bytes", () => expect(hexDump("48690a")).toMatch(/^00000000 {2}48 69 0a\s+Hi\.$/));
});

group("pending changes", () => {
  const key = ["id"];
  it("forgets a change that was undone by hand", () => {
    const a = setCell(nothing, page, key, 0, 1, { t: "text", v: "Bea" });
    expect(toChanges(a)).toEqual([{ kind: "update", key: { id: { t: "text", v: "1" } }, original: { name: { t: "text", v: "Ann" } }, values: { name: { t: "text", v: "Bea" } } }]);
    expect(pendingCount(setCell(a, page, key, 0, 1, { t: "text", v: "Ann" }))).toBe(0);
  });
  it("tells NULL from an empty text", () => {
    expect(pendingCount(setCell(nothing, page, key, 1, 1, { t: "null" }))).toBe(0);
    expect(pendingCount(setCell(nothing, page, key, 1, 1, { t: "text", v: "" }))).toBe(1);
  });
  it("does not compare with a shortened value", () => {
    const [c] = toChanges(setCell(nothing, page, key, 2, 1, { t: "text", v: "x" }));
    expect(c).toMatchObject({ kind: "update", original: {} });
  });
  it("deletes first and inserts last", () => {
    let p = setCell(nothing, page, key, 0, 1, { t: "text", v: "x" });
    p = toggleDelete({ ...p, inserts: [{ id: "n", values: copyRow(page, 1, new Set(["id"])) }] }, page, key, [1]);
    p = setNew(p, "n", "name", { t: "text", v: "new" });
    expect(toChanges(p).map((c) => c.kind)).toEqual(["delete", "update", "insert"]);
    expect(overlay(p, page).rows.map((r) => r[1])).toEqual(["new", "x", null, { t: "long", n: 90000 }]);
    // Deleting a changed row drops its change. Doing it again restores the row.
    p = toggleDelete(p, page, key, [0]);
    expect(Object.keys(p.updates)).toHaveLength(0);
    expect(Object.keys(toggleDelete(p, page, key, [0, 1]).deletes)).toHaveLength(0);
  });
  it("finds values that cannot be right", () => {
    const c = (category: string, nullable = true) => ({ category, typeName: "", nullable }) as Parameters<typeof problem>[1];
    expect(problem({ t: "text", v: "1.5e3" }, c("number"))).toBeNull();
    expect(problem({ t: "text", v: "1,5" }, c("number"))).not.toBeNull();
    expect(problem({ t: "text", v: "{a:1}" }, c("json"))).not.toBeNull();
    expect(problem({ t: "null" }, c("text", false))).not.toBeNull();
    expect(problem({ t: "default" }, c("text", false))).toBeNull();
  });
});

group("completion", () => {
  const known: Known = { engine: "postgres", schema: "public", schemas: ["public", "archive"], tables: [customers, orders], keywordCase: "upper" };
  const at = (sql: string) => suggest(sql.replace("|", ""), sql.indexOf("|"), known).sort((a, b) => a.rank - b.rank);
  it("finds tables with their aliases", () => {
    expect(references(tokens('select * from a, "B c" as x join s.d y on true where 1=1'))).toEqual([
      { schema: "", table: "a", alias: "" },
      { schema: "", table: "B c", alias: "x" },
      { schema: "s", table: "d", alias: "y" },
    ]);
  });
  it("offers tables after FROM and columns of an alias", () => {
    expect(at("select * from |").slice(0, 2).map((s) => s.label)).toEqual(["customers", "orders"]);
    expect(at("select o.| from orders o").map((s) => s.insert)).toEqual(["id", "customer_id", '"select"']);
  });
  it("offers the foreign key as a join condition", () => {
    expect(at("select * from customers c join orders o on |")[0]!.insert).toBe("o.customer_id = c.id");
  });
  it("is silent inside of text and comments", () => {
    expect(at("select 'cust|")).toEqual([]);
    expect(at("select 1 -- cust|")).toEqual([]);
  });
  it("only looks at the statement around the cursor", () => {
    expect(around("select ';'; select 2; select 3", 15).text).toBe(" select 2");
  });
});

group("diagram", () => {
  const all = [customers, orders, reviews];
  const declared = links(all, []);
  it("keeps guesses apart from declared keys", () => {
    expect(declared.map((l) => l.kind)).toEqual(["declared"]);
    const g = guesses(all, declared);
    // reviews.order_id is text and orders.id a number, so that is no guess.
    expect(g.map((l) => [l.kind, l.from, l.fromColumns[0], l.to])).toEqual([["guess", "public.reviews", "customer_id", "public.customers"]]);
  });
  it("drops drawn relations whose column is gone", () => {
    const r = (column: string) => ({ id: column, from: { table: "public.reviews", column }, to: { table: "public.customers", column: "id" } });
    expect(links(all, [r("customer_id"), r("gone")]).map((l) => l.kind)).toEqual(["declared", "own"]);
  });
  it("never moves what the user arranged", () => {
    const boxes = ["public.customers", "public.orders", "public.reviews"].map((id) => ({ id, height: 80 }));
    const auto = arrange(boxes, declared);
    expect(auto["public.customers"]!.x).toBeLessThan(auto["public.orders"]!.x);
    const kept = { "public.customers": { x: 7, y: 9 } };
    const p = place(boxes, declared, kept);
    expect(p["public.customers"]).toEqual({ x: 7, y: 9 });
    expect(p["public.orders"]!.y).toBeGreaterThan(80);
  });
  it("starts without views, unless there is nothing else", () => {
    const view = { ...customers, name: "v", kind: "view" };
    expect(startHidden([customers, view])).toEqual(["public.v"]);
    expect(startHidden([view])).toEqual([]);
  });
  it("escapes names in the image", () => {
    const t = { ...customers, name: "<b>&" };
    const { svg } = toSvg([{ table: t, x: 0, y: 0, rows: t.columns }], [], "x", () => "#000", false);
    expect(svg).toContain("&lt;b&gt;&amp;");
    expect(new DOMParser().parseFromString(svg, "image/svg+xml").querySelector("parsererror")).toBeNull();
  });
});

group("shortcuts", () => {
  const press = (code: string, key: string, mods: Partial<KeyboardEventInit> = {}, mac = true) => eventKeys(new KeyboardEvent("keydown", { code, key, ...mods }), mac);
  it("reads the position of the key when modifiers change the character", () => {
    expect(press("KeyF", "Ï", { altKey: true, shiftKey: true })).toBe("alt+shift+f");
    expect(press("KeyT", "T", { metaKey: true, shiftKey: true })).toBe("mod+shift+t");
    expect(press("KeyT", "t", { ctrlKey: true }, false)).toBe("mod+t");
    expect(press("ShiftLeft", "Shift", { shiftKey: true })).toBeNull();
  });
  it("accepts custom keys, but none that type text", () => {
    expect(shortcutMap({ run: "f9", palette: "" }).get("f9")).toBe("run");
    expect([...shortcutMap({ palette: "" }).values()]).not.toContain("palette");
    expect([isUsable("a"), isUsable("shift+a"), isUsable("mod+a"), isUsable("f5")]).toEqual([false, false, true, true]);
    expect(normal("shift+mod+K")).toBe("mod+shift+k");
  });
});

it("writes sizes, times and missing measurements", () => {
  expect([bytes(1023), bytes(1536), bytes(20 * 1024 ** 3)]).toEqual(["1,023 B", "1.5 KB", "20 GB"]);
  expect([duration(0), duration(0.5), duration(1500), duration(3_700_000)]).toEqual(["0 ms", "0.50 ms", "1.50 s", "1 h 1 min"]);
  expect(metric(null, "count")).toBe("n/a");
  expect(metric(0, "count")).toBe("0");
});
