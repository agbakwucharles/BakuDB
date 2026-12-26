import type { Engine, Profile } from "./types";
import { ENGINES } from "./format";

export function emptyProfile(engine: Engine = "postgres"): Profile {
  return {
    id: "",
    name: "",
    engine,
    host: "localhost",
    port: ENGINES[engine].port,
    socket: null,
    database: engine === "redis" ? "0" : "",
    username: { postgres: "postgres", mysql: "root", mariadb: "root" }[engine as string] ?? "",
    file: "",
    tls: { mode: "verify", caFile: null, certFile: null, keyFile: null },
    ssh: null,
    readOnly: false,
    connectTimeoutSecs: 15,
    queryTimeoutSecs: 0,
    maxConnections: 5,
    options: "",
    groupId: null,
    favorite: false,
    environment: "",
    notes: "",
  };
}
export const isLocal = (host: string) => /^(localhost|127(\.\d+){3}|::1|\[::1\])$/i.test(host.trim());

/** Local servers rarely have a certificate, others should always be checked. */
export const usualTls = (p: Pick<Profile, "host" | "socket">) => (p.socket || isLocal(p.host) ? "prefer" : "verify");

export const address = (p: Profile) =>
  p.engine === "sqlite" ? p.file : `${p.username ? `${p.username}@` : ""}${p.socket ?? `${p.host}${p.port && p.port !== ENGINES[p.engine].port ? `:${p.port}` : ""}`}${p.database ? `/${p.database}` : ""}`;

/** What to know about well-known hosting services, by their host names */
export function hostHint(host: string, port: number): string | null {
  const h = host.trim().toLowerCase();
  if (h.endsWith(".pooler.supabase.com"))
    return `Supabase pooler${port === 6543 ? " in transaction mode: settings and temporary tables do not survive between transactions. Port 5432 gives you a session of your own" : ""}. Its certificate is signed by Supabase's own authority. To verify it, download the certificate from the database settings of your project and select it as CA file.`;
  if (h.endsWith(".supabase.co")) return "Supabase direct connection. The host may only have an IPv6 address: if it cannot be reached, use the pooler host. To verify the certificate, download it from the database settings of your project and select it as CA file.";
  if (h.endsWith(".neon.tech")) return h.includes("-pooler.") ? "Neon pooled connection: settings and temporary tables do not survive between transactions. Remove “-pooler” from the host name for a direct connection." : "Neon starts an idle database on demand, so the first connection can take a few seconds.";
  if (h.endsWith(".rlwy.net")) return "Railway's proxy uses a certificate that no public authority signed. “Encrypt without verification” connects, but cannot tell who answers.";
  if (h.endsWith(".rds.amazonaws.com")) return "To verify the certificate of Amazon RDS, download the RDS certificate bundle from AWS and select it as CA file.";
  return null;
}
