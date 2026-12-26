// The editor, with only the languages and features BakuDB uses. Everything is part of the app: nothing is loaded from the network.
import * as monaco from "monaco-editor/editor/editor.api";
import "monaco-editor/features/register.all";
import "monaco-editor/languages/definitions/mysql/register";
import "monaco-editor/languages/definitions/pgsql/register";
import "monaco-editor/languages/definitions/python/register";
import "monaco-editor/languages/definitions/sql/register";
import "monaco-editor/languages/definitions/typescript/register";
import "monaco-editor/languages/features/json/register";
import EditorWorker from "monaco-editor/editor/editor.worker?worker";
import JsonWorker from "monaco-editor/languages/features/json/json.worker?worker";
import { suggest, type Known } from "./complete";

window.MonacoEnvironment = { getWorker: (_: unknown, label: string) => (label === "json" ? new JsonWorker() : new EditorWorker()) };

const css = (name: string) => getComputedStyle(document.documentElement).getPropertyValue(name).trim();
/** Editor colours follow the theme of the app. */
export function editorTheme(choice: "auto" | "dark" | "light" | "contrast", dark: boolean) {
  if (choice === "contrast") return dark ? "hc-black" : "hc-light";
  const isDark = choice === "auto" ? dark : choice === "dark";
  const own = isDark === dark;
  const colors: Record<string, string> = own
    ? { "editor.background": css("--background"), "editorGutter.background": css("--background"), "editorLineNumber.foreground": css("--faint"), "editorWidget.background": css("--surface"), "editorSuggestWidget.background": css("--surface"), "editorWidget.border": css("--border") }
    : {};
  const name = `baku-${isDark ? "dark" : "light"}${own ? "" : "-plain"}`;
  // A colour that is not a hex value would make the whole theme fail.
  const valid = Object.fromEntries(Object.entries(colors).filter(([, v]) => /^#[0-9a-f]{6}$/i.test(v)));
  monaco.editor.defineTheme(name, { base: isDark ? "vs-dark" : "vs", inherit: true, rules: isDark ? [{ token: "string.sql", foreground: "ce9178" }] : [], colors: valid });
  return name;
}

/** Each model says what its names refer to. */
type Source = () => Promise<Known | null>;
const sources = new Map<string, Source>();
export function setSource(model: monaco.editor.ITextModel, s: Source) {
  sources.set(model.uri.toString(), s);
  return () => void sources.delete(model.uri.toString());
}

const KIND = {
  column: monaco.languages.CompletionItemKind.Field,
  table: monaco.languages.CompletionItemKind.Struct,
  view: monaco.languages.CompletionItemKind.Interface,
  schema: monaco.languages.CompletionItemKind.Module,
  keyword: monaco.languages.CompletionItemKind.Keyword,
  function: monaco.languages.CompletionItemKind.Function,
  join: monaco.languages.CompletionItemKind.Snippet,
  cte: monaco.languages.CompletionItemKind.Variable,
};
// The languages bring their own list of keywords. Ours replaces it, because it knows the context.
for (const language of ["sql", "pgsql", "mysql"])
  monaco.languages.registerCompletionItemProvider(language, {
    triggerCharacters: [".", " "],
    async provideCompletionItems(model, position, context) {
      const known = await sources.get(model.uri.toString())?.();
      if (!known) return { suggestions: [] };
      const text = model.getValue();
      const offset = model.getOffsetAt(position);
      const list = suggest(text, offset, known);
      // After a space, only names that belong there are worth a popup.
      const shown = context.triggerCharacter === " " ? (/\b(from|join|update|into|on|table)\s+$/i.test(text.slice(0, offset)) ? list.filter((s) => s.rank <= 1) : []) : list;
      const w = model.getWordUntilPosition(position);
      const range = { startLineNumber: position.lineNumber, endLineNumber: position.lineNumber, startColumn: w.startColumn, endColumn: w.endColumn };
      return {
        suggestions: shown.map((s) => ({
          label: { label: s.label, description: s.detail },
          kind: KIND[s.kind],
          insertText: s.insert,
          filterText: s.label,
          insertTextRules: s.kind === "function" ? monaco.languages.CompletionItemInsertTextRule.InsertAsSnippet : undefined,
          documentation: s.doc,
          sortText: `${s.rank + 1}${s.label.toLowerCase()}`,
          range,
        })),
      };
    },
  });

export { monaco };
