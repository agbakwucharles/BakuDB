import { call } from "@/lib/api";
import { baseName } from "@/lib/format";
import { attempt, toast } from "@/store";
import { pickFile } from "./ProfileDialog";

/** Asks where to store a text, and writes it there. */
export async function saveText(title: string, name: string, content: string) {
  const path = await pickFile(title, "save", name);
  if (path && (await attempt(call("file_save", { path, content, base64: false }))) !== undefined) toast("ok", `Saved ${baseName(path)}`);
}
