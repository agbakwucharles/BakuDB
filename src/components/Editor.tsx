import { useEffect, useRef } from "react";
import { editorTheme, monaco, setSource } from "@/lib/monaco";
import type { Known } from "@/lib/complete";
import { cn } from "@/lib/utils";
import { useApp } from "@/store";

export type CodeEditor = monaco.editor.IStandaloneCodeEditor;

export interface EditorProps {
  value: string;
  onChange?: (v: string) => void;
  language: string;
  label: string;
  readOnly?: boolean;
  onReady?: (e: CodeEditor) => void;
  /** Names for completion */
  known?: () => Promise<Known | null>;
  className?: string;
  lines?: "on" | "off";
}

/** A Monaco editor. `value` may change from outside, for example when a saved query is loaded. */
export function Editor({ value, onChange, language, label, readOnly, onReady, known, className, lines = "on" }: EditorProps) {
  const box = useRef<HTMLDivElement>(null);
  const editor = useRef<CodeEditor | null>(null);
  const latest = useRef({ onChange, onReady, known });
  useEffect(() => {
    latest.current = { onChange, onReady, known };
  });
  const settings = useApp((s) => s.settings);
  const dark = useApp((s) => s.dark);
  const options = {
    fontSize: settings?.editorFontSize ?? 13,
    tabSize: settings?.editorTabSize ?? 2,
    wordWrap: settings?.editorWordWrap ? ("on" as const) : ("off" as const),
    minimap: { enabled: settings?.editorMinimap ?? false },
    quickSuggestions: settings?.autocomplete ?? true,
    suggestOnTriggerCharacters: settings?.autocomplete ?? true,
    readOnly: readOnly ?? false,
    lineNumbers: lines,
  };
  const choice = settings?.editorTheme ?? "auto";
  const optionsKey = JSON.stringify(options);

  useEffect(() => {
    if (!box.current) return;
    const model = monaco.editor.createModel(value, language);
    const e = monaco.editor.create(box.current, {
      ...options,
      model,
      theme: editorTheme(choice, dark),
      automaticLayout: true,
      scrollBeyondLastLine: false,
      fontFamily: 'ui-monospace, "SF Mono", "Cascadia Mono", "JetBrains Mono", Menlo, Consolas, monospace',
      renderLineHighlight: readOnly ? "none" : "line",
      padding: { top: 8, bottom: 8 },
      ariaLabel: label,
      fixedOverflowWidgets: true,
      wordBasedSuggestions: "off",
      stickyScroll: { enabled: false },
      glyphMargin: false,
      lineDecorationsWidth: 10,
      lineNumbersMinChars: 3,
      folding: lines === "on",
      scrollbar: { verticalScrollbarSize: 10, horizontalScrollbarSize: 10, alwaysConsumeMouseWheel: false },
      // Text that only looks like ordinary text can hide what a statement does.
      unicodeHighlight: { ambiguousCharacters: false, invisibleCharacters: true },
    });
    editor.current = e;
    const change = model.onDidChangeContent(() => latest.current.onChange?.(model.getValue()));
    const forget = setSource(model, () => latest.current.known?.() ?? Promise.resolve(null));
    latest.current.onReady?.(e);
    return () => {
      change.dispose();
      forget();
      e.dispose();
      model.dispose();
      editor.current = null;
    };
    // The editor is made once. The effects below keep it up to date.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    const m = editor.current?.getModel();
    if (!m || m.getValue() === value) return;
    // An edit instead of a new text, so it can be undone.
    m.pushEditOperations([], [{ range: m.getFullModelRange(), text: value }], () => null);
  }, [value]);
  useEffect(() => {
    const m = editor.current?.getModel();
    if (m) monaco.editor.setModelLanguage(m, language);
  }, [language]);
  useEffect(() => {
    editor.current?.updateOptions(JSON.parse(optionsKey) as monaco.editor.IEditorOptions);
  }, [optionsKey]);
  useEffect(() => {
    monaco.editor.setTheme(editorTheme(choice, dark));
  }, [choice, dark]);

  return <div ref={box} className={cn("h-full min-h-0 w-full", className)} />;
}
