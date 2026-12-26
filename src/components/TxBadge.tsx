import { duration } from "@/lib/format";
import { useNow } from "./common";
import { Badge } from "./ui";

/** An open transaction, with a warning once it is older than the limit in seconds */
export function TxBadge({ since, failed, limit }: { since: number | null; failed: boolean; limit: number }) {
  const now = useNow(1000);
  const ms = since === null ? null : Math.max(0, now - since);
  const long = ms !== null && ms > limit * 1000;
  return (
    <Badge tone={failed ? "bad" : "warn"} className={long ? "border-warn" : undefined}>
      {failed ? "Transaction failed, roll back" : `Transaction open${ms === null ? "" : ` ${ms < 60_000 ? `${Math.floor(ms / 1000)} s` : duration(ms)}`}`}
      {long && !failed && ", holding locks"}
    </Badge>
  );
}
