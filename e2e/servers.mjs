// Throwaway servers for the end-to-end test. Each lives in its own temporary folder and ends with this process.
//
// BAKUDB_TEST_PG, BAKUDB_TEST_MYSQL, BAKUDB_TEST_REDIS and BAKUDB_TEST_MONGO name the folders with the
// programs. Without them the PATH is searched, and what is not found is skipped. BAKUDB_TEST_MARIADB replaces MySQL.
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import net from "node:net";
import { delimiter, join } from "node:path";

export const PASSWORD = "e2e pass:word";
const ended = [];
process.on("exit", () => ended.forEach((f) => f()));
for (const s of ["SIGINT", "SIGTERM"]) process.on(s, () => process.exit(1));

export function temp() {
  const dir = mkdtempSync(join("/tmp", "bkdb-e2e-"));
  ended.push(() => rmSync(dir, { recursive: true, force: true }));
  return dir;
}
const freePort = () =>
  new Promise((ok) => {
    const s = net.createServer().listen(0, "127.0.0.1", () => {
      const { port } = s.address();
      s.close(() => ok(port));
    });
  });
function find(variable, program) {
  const dir = [process.env[variable], ...(process.env.PATH ?? "").split(delimiter)].find((d) => d && existsSync(join(d, program)));
  if (!dir) {
    if (process.env.BAKUDB_TEST_REQUIRE) throw new Error(`${program} was not found. Set ${variable}.`);
    console.log(`  skipped: ${program} was not found (${variable})`);
  }
  return dir;
}
async function serve(dir, program, args, port) {
  const child = spawn(program, args, { stdio: ["ignore", "pipe", "pipe"] });
  let log = "";
  for (const s of [child.stdout, child.stderr]) s.on("data", (d) => (log = (log + d).slice(-4000)));
  // Before the folder is removed. PostgreSQL gets a signal it can handle: killed outright, it would leave its shared
  // memory behind, and macOS allows only 32 such segments.
  ended.unshift(() => {
    child.kill(program.endsWith("postgres") ? "SIGQUIT" : "SIGKILL");
    const until = Date.now() + 10_000;
    // The exit handler cannot wait for events. The pid file goes away when PostgreSQL has cleaned up.
    while (existsSync(join(dir, "data", "postmaster.pid")) && Date.now() < until) Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 20);
  });
  for (let i = 0; i < 800; i++) {
    if (child.exitCode !== null) break;
    if (await new Promise((ok) => net.connect(port, "127.0.0.1").on("connect", function () { this.destroy(); ok(true); }).on("error", () => ok(false)))) return child;
    await new Promise((ok) => setTimeout(ok, 50));
  }
  throw new Error(`${program} did not start:\n${log}`);
}

export async function postgres(sql) {
  const bin = find("BAKUDB_TEST_PG", "initdb");
  if (!bin) return null;
  const [dir, port] = [temp(), await freePort()];
  writeFileSync(join(dir, "pw"), PASSWORD);
  execFileSync(join(bin, "initdb"), ["-U", "postgres", "-A", "scram-sha-256", "-E", "UTF8", "--no-locale", "--no-sync", "--pwfile", join(dir, "pw"), "-D", join(dir, "data")], { stdio: "ignore" });
  await serve(dir, join(bin, "postgres"), ["-D", join(dir, "data"), "-c", "listen_addresses=127.0.0.1", "-c", `port=${port}`, "-c", `unix_socket_directories=${dir}`, "-c", "fsync=off", "-c", "shared_preload_libraries=pg_stat_statements"], port);
  const env = { ...process.env, PGPASSWORD: PASSWORD, PGHOST: "127.0.0.1", PGPORT: String(port), PGUSER: "postgres" };
  for (let i = 0; i < 200; i++) {
    try {
      execFileSync(join(bin, "pg_isready"), ["-q"], { env });
      break;
    } catch {
      await new Promise((ok) => setTimeout(ok, 50));
    }
  }
  const psql = (db, text) => execFileSync(join(bin, "psql"), ["-X", "-q", "-v", "ON_ERROR_STOP=1", "-At", "-d", db], { env, input: text }).toString();
  psql("postgres", "CREATE DATABASE shop; CREATE DATABASE staging; CREATE DATABASE restored;");
  if (sql) psql("shop", sql);
  return { port, dir, bin, psql };
}

export async function mysql(sql) {
  const maria = !!process.env.BAKUDB_TEST_MARIADB;
  const program = maria ? "mariadbd" : "mysqld";
  const bin = find(maria ? "BAKUDB_TEST_MARIADB" : "BAKUDB_TEST_MYSQL", program);
  if (!bin) return null;
  const [dir, port] = [temp(), await freePort()];
  const init = join(dir, "init.sql");
  // MariaDB comes with these users, and calls 127.0.0.1 localhost.
  const users = maria ? ["localhost", "127.0.0.1"].map((h) => `ALTER USER 'root'@'${h}' IDENTIFIED BY '${PASSWORD}'`) : [`CREATE USER 'root'@'127.0.0.1' IDENTIFIED BY '${PASSWORD}'`, "GRANT ALL ON *.* TO 'root'@'127.0.0.1' WITH GRANT OPTION"];
  writeFileSync(init, [...users, "CREATE DATABASE shop", "USE shop", ...sql].map((s) => `${s.replace(/\s*\n\s*/g, " ")};`).join("\n"));
  const data = `--datadir=${join(dir, "data")}`;
  if (maria) {
    const install = [bin, join(bin, "..", "scripts")].map((d) => join(d, "mariadb-install-db")).find(existsSync);
    execFileSync(install, ["--no-defaults", "--auth-root-authentication-method=normal", "--skip-test-db", `--basedir=${join(bin, "..")}`, data], { stdio: "ignore" });
  } else execFileSync(join(bin, "mysqld"), ["--no-defaults", "--initialize-insecure", data], { stdio: "ignore" });
  await serve(dir, join(bin, program), ["--no-defaults", data, `--port=${port}`, "--bind-address=127.0.0.1", ...(maria ? [] : ["--mysqlx=OFF"]), `--socket=${join(dir, "s")}`, `--init-file=${init}`], port);
  return { port, dir, engine: maria ? "mariadb" : "mysql" };
}

export async function redis() {
  const bin = find("BAKUDB_TEST_REDIS", "redis-server");
  if (!bin) return null;
  const [dir, port] = [temp(), await freePort()];
  writeFileSync(join(dir, "conf"), `port ${port}\nbind 127.0.0.1\nsave ""\ndir ${dir}\nrequirepass "${PASSWORD}"\n`);
  await serve(dir, join(bin, "redis-server"), [join(dir, "conf")], port);
  return { port, dir };
}

export async function mongo() {
  const bin = find("BAKUDB_TEST_MONGO", "mongod");
  if (!bin) return null;
  const [dir, port] = [temp(), await freePort()];
  mkdirSync(join(dir, "data"));
  await serve(dir, join(bin, "mongod"), ["--dbpath", join(dir, "data"), "--port", String(port), "--bind_ip", "127.0.0.1", "--nounixsocket"], port);
  return { port, dir };
}

/** The real backend, with the built UI. Passwords stay in its memory, never in the credential store of this computer. */
export async function bridge(env = {}) {
  const [dir, port] = [temp(), await freePort()];
  const exe = join("target", "debug", "examples", process.platform === "win32" ? "devbridge.exe" : "devbridge");
  const child = spawn(exe, [dir, String(port)], { stdio: ["ignore", "pipe", "inherit"], env: { ...process.env, ...env } });
  ended.unshift(() => child.kill());
  await new Promise((ok, fail) => {
    child.stdout.on("data", (d) => String(d).includes("dev bridge") && ok());
    child.on("exit", (code) => fail(new Error(`The bridge stopped with code ${code}`)));
  });
  const url = `http://127.0.0.1:${port}`;
  const post = (path, body = "") => fetch(url + path, { method: "POST", headers: { "x-bakudb-bridge": "1" }, body });
  return { url, dir, pick: (path) => post("/test/pick", path), clipboard: async () => (await post("/test/clipboard")).text() };
}
export const read = (path) => readFileSync(path, "utf8");
