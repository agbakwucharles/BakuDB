import { readdirSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { confirm } from "@/components/common";
import { TipProvider } from "@/components/ui";
import { answer, useApp } from "@/store";
import { isLonely, ticks, withGaps } from "@/components/charts";
import { misestimate, ownShare, PlanView } from "@/components/PlanView";
import { TxBadge } from "@/components/TxBadge";
import { previewSql } from "@/dialogs/SqlPreview";
import type { Plan, PlanNode, Statement } from "@/lib/types";
import { bsonText, bsonType, toGrid } from "@/tabs/MongoTab";
import { rates, thin } from "@/tabs/MonitorTab";
import { addChange, parseTtl } from "@/tabs/RedisTab";
import { statementAt, unitOffset } from "@/tabs/SqlTab";
import { backend } from "./backend";

/** Shows what the app shows on top of its pages. */
const DialogHost = () => useApp((s) => s.modals).map((m) => <div key={m.id}>{m.render((v) => answer(m, v))}</div>);

describe("the contract with the backend", () => {
  const files = (dir: string): string[] => readdirSync(dir).flatMap((f) => (statSync(join(dir, f)).isDirectory() ? files(join(dir, f)) : [join(dir, f)]));
  const ui = files("src").filter((f) => /\.tsx?$/.test(f) && !f.includes("test"));
  const used = new Set(ui.flatMap((f) => [...readFileSync(f, "utf8").matchAll(/\bcall(?:<(?:[^<>]|<(?:[^<>]|<[^<>]*>)*>)*>)?\(\s*"(\w+)"/g)].map((m) => m[1]!)));
  const known = new Set([...readFileSync("src-tauri/src/command_list.rs", "utf8").matchAll(/"(\w+)"/g)].map((m) => m[1]!));
  it("only calls commands that exist", () => {
    expect(used.size).toBeGreaterThan(60);
    expect([...used].filter((c) => !known.has(c))).toEqual([]);
  });
  it("uses every command", () => expect([...known].filter((c) => !used.has(c))).toEqual([]));
});

describe("statements", () => {
  const text = "select 1; select 2;\n\nselect 3";
  const list = [[0, 8], [10, 18], [21, 29]].map(([start, end]) => ({ start, end })) as unknown as Statement[];
  const at = (o: number) => list.indexOf(statementAt(list, o, text)!);
  it("picks the one at the cursor", () => {
    expect([at(3), at(12), at(19), at(20), at(25)]).toEqual([0, 1, 1, 2, 2]);
    expect(statementAt([], 0, "")).toBeUndefined();
  });
  it("counts characters the way the editor does", () => expect(unitOffset("a😀b", 2)).toBe(3));
});

describe("plans", () => {
  const node = (o: Partial<PlanNode>): PlanNode => ({ title: "Seq Scan", target: "t", joinType: null, details: [], estimatedRows: 10, actualRows: null, loops: null, startupCost: 0, totalCost: 10, actualMs: null, children: [], ...o }) as PlanNode;
  it("takes the children off, and never invents a number", () => {
    expect(ownShare(node({ totalCost: 10, children: [node({ totalCost: 4 })] }), false)).toBe(6);
    expect(ownShare(node({ actualMs: 5, loops: 1, children: [node({ actualMs: 2, loops: 3 })] }), true)).toBe(0);
    expect(ownShare(node({}), true)).toBeNull();
    expect(misestimate(node({ actualRows: 1000 }))).toBe(100);
    expect(misestimate(node({}))).toBeNull();
  });
  it("says whether the numbers were measured", () => {
    const plan = { measured: false, root: node({}), notes: [], text: "", planningMs: null, executionMs: null } as unknown as Plan;
    render(<PlanView plan={plan} />, { wrapper: TipProvider });
    expect(screen.getByText("Estimated")).toBeTruthy();
    expect(screen.queryByText("Measured")).toBeNull();
  });
});

describe("measurements", () => {
  const s = (ts: number, x: number | null) => ({ ts, values: { x } });
  it("has no rate after a restart or without a value", () => {
    expect(rates([s(0, 10), s(2000, 30), s(4000, 5), s(6000, null)], "x").map((r) => r.v)).toEqual([10, null, null]);
  });
  it("leaves gaps where nothing was measured", () => {
    expect(withGaps([{ ts: 0, v: 1 }, { ts: 1000, v: 1 }, { ts: 9000, v: 1 }], 1000)).toHaveLength(4);
    expect(isLonely([{ ts: 0, v: null }, { ts: 1, v: 3 }, { ts: 2 }], 1, "v")).toBe(true);
    expect(thin(Array.from({ length: 100 }, (_, i) => ({ ts: i, v: i % 2 ? null : 4 })), 10).every((r) => r.v === 4)).toBe(true);
  });
  it("uses round marks", () => {
    expect(ticks(1, "count")).toEqual([0, 1]);
    expect(ticks(0, "count")).toEqual([0, 1]);
    expect(ticks(7, "count")).toEqual([0, 5, 10]);
    expect(ticks(100, "percent")).toEqual([0, 50, 100]);
    expect(ticks(0.03)).toEqual([0, 0.01, 0.02, 0.03]);
    expect(ticks(3 * 1024 ** 2, "bytes")).toEqual([0, 1, 2, 3].map((n) => n * 1024 ** 2));
  });
});

describe("Redis", () => {
  it("reads lifetimes", () => {
    expect([parseTtl("90"), parseTtl("15m"), parseTtl("2 h"), parseTtl("0"), parseTtl("soon")]).toEqual([90_000, 900_000, 7_200_000, null, null]);
  });
  it("makes the change for each type", () => {
    const e = { key: "k", kind: "stream", name: "", value: "a: 1\nb: x: y", front: false, ttl: "" };
    const plain = (v: string) => ({ v, hex: false });
    expect(addChange(e, true)).toEqual({ op: "streamAdd", fields: [[plain("a"), plain("1")], [plain("b"), plain("x: y")]], create: true });
    expect(addChange({ ...e, kind: "zset", name: "1.5", value: "m" }, false)).toEqual({ op: "sortedAdd", member: plain("m"), score: "1.5", create: false });
  });
});

describe("MongoDB", () => {
  it("names the types and shows exact values", () => {
    expect(bsonType({ $numberDecimal: "1.10" })).toBe("Decimal128");
    expect(bsonText({ $numberLong: "9007199254740993" })).toBe("9007199254740993");
    expect(bsonText({ a: [1] })).toBe('{"a":[1]}');
  });
  it("lists the fields that appear, with every type they have", () => {
    const g = toGrid(['{"name":"a","_id":{"$oid":"1"},"n":1}', '{"_id":{"$oid":"2"},"n":"x"}']);
    expect(g.columns.map((c) => [c.name, c.typeName])).toEqual([["_id", "ObjectId"], ["name", "string"], ["n", "number, string"]]);
    expect(g.rows[1]).toEqual(["2", null, "x"]);
  });
});

describe("dialogs", () => {
  it("needs the name before something is destroyed", async () => {
    render(<DialogHost />, { wrapper: TipProvider });
    let answer: boolean | undefined;
    act(() => void confirm({ title: "Drop it?", action: "Drop", danger: true, type: "orders" }).then((v) => (answer = v)));
    const go = await screen.findByRole<HTMLButtonElement>("button", { name: "Drop" });
    expect(go.disabled).toBe(true);
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "orders" } });
    expect(go.disabled).toBe(false);
    fireEvent.click(go);
    await waitFor(() => expect(answer).toBe(true));
  });
  it("starts on Cancel", async () => {
    render(<DialogHost />, { wrapper: TipProvider });
    act(() => void confirm({ title: "Sure?", action: "Go", danger: true }));
    expect(document.activeElement).toBe(await screen.findByRole("button", { name: "Cancel" }));
  });
  it("runs exactly the statements it shows, and keeps the dialog open after an error", async () => {
    backend.replies.ddl_run = { ran: 1, rolledBack: true, partial: false, failed: "BAD", error: { kind: "query", message: "no such table" } };
    render(<DialogHost />, { wrapper: TipProvider });
    act(() => void previewSql({ statements: ["GOOD", "BAD"], warnings: ["Careful"], transactional: true, destructive: false }, { id: "x", database: "d", title: "Change" }));
    await screen.findByText("Careful");
    fireEvent.click(screen.getByRole("button", { name: "Run" }));
    await screen.findByText("Everything was undone. Nothing has changed.");
    expect(backend.calls.at(-1)).toEqual(["ddl_run", { id: "x", database: "d", plan: { before: [], statements: ["GOOD", "BAD"], after: [], transactional: true, trial: false }, op: null }]);
  });
});

it("warns about an old transaction", () => {
  const { rerender } = render(<TxBadge since={Date.now() - 5000} failed={false} limit={60} />);
  expect(screen.getByText(/^Transaction open 5 s$/)).toBeTruthy();
  rerender(<TxBadge since={Date.now() - 120_000} failed={false} limit={60} />);
  expect(screen.getByText(/holding locks/)).toBeTruthy();
});
