import type { Engine, Metric } from "./types";

export const ENGINES: Record<Engine, { label: string; port: number; short: string }> = {
  postgres: { label: "PostgreSQL", port: 5432, short: "PG" },
  mysql: { label: "MySQL", port: 3306, short: "MY" },
  mariadb: { label: "MariaDB", port: 3306, short: "MA" },
  sqlite: { label: "SQLite", port: 0, short: "SL" },
  redis: { label: "Redis", port: 6379, short: "RE" },
  mongodb: { label: "MongoDB", port: 27017, short: "MO" },
};

const whole = new Intl.NumberFormat("en-US", { maximumFractionDigits: 0 });
const short = new Intl.NumberFormat("en-US", { maximumFractionDigits: 2 });
export const count = (n: number) => (Number.isInteger(n) ? whole.format(n) : short.format(n));
export const plural = (n: number, one: string, many = `${one}s`) => `${whole.format(n)} ${n === 1 ? one : many}`;

export function bytes(n: number) {
  const units = ["B", "KB", "MB", "GB", "TB", "PB"];
  let i = 0;
  while (Math.abs(n) >= 1024 && i < units.length - 1) {
    n /= 1024;
    i++;
  }
  return `${i === 0 ? whole.format(n) : n.toFixed(n < 10 ? 1 : 0)} ${units[i]}`;
}
export function duration(ms: number) {
  if (ms === 0) return "0 ms";
  if (ms < 1) return `${ms.toFixed(2)} ms`;
  if (ms < 1000) return `${ms < 10 ? ms.toFixed(1) : Math.round(ms)} ms`;
  const s = ms / 1000;
  if (s < 60) return `${s.toFixed(s < 10 ? 2 : 1)} s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m} min ${Math.floor(s % 60)} s`;
  const h = Math.floor(m / 60);
  return h < 48 ? `${h} h ${m % 60} min` : `${Math.floor(h / 24)} days ${h % 24} h`;
}
export const metric = (v: number | null | undefined, unit: Metric["unit"] | "rate"): string => {
  if (v === null || v === undefined) return "n/a";
  if (unit === "bytes") return bytes(v);
  if (unit === "ms") return duration(v);
  if (unit === "seconds") return duration(v * 1000);
  if (unit === "percent") return `${v.toFixed(1)}%`;
  if (unit === "rate") return `${short.format(v)}/s`;
  return count(v);
};

const pad = (n: number) => String(n).padStart(2, "0");
export const clock = (ts: number, seconds = false) => {
  const d = new Date(ts);
  return `${pad(d.getHours())}:${pad(d.getMinutes())}${seconds ? `:${pad(d.getSeconds())}` : ""}`;
};
export const dateTime = (ts: number) => {
  const d = new Date(ts);
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${clock(ts)}`;
};
export function ago(ts: number, now = Date.now()) {
  const s = Math.max(0, (now - ts) / 1000);
  if (s < 60) return "just now";
  if (s < 3600) return `${Math.floor(s / 60)} min ago`;
  if (s < 86400) return `${Math.floor(s / 3600)} h ago`;
  if (s < 86400 * 14) return plural(Math.floor(s / 86400), "day") + " ago";
  return dateTime(ts).slice(0, 10);
}
export const baseName = (path: string) => path.split(/[\\/]/).pop() ?? path;
