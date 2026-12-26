// Starts everything the end-to-end test uses and keeps it running, to look at the app by hand.
//   node e2e/dev.mjs
import { writeFileSync } from "node:fs";
import { MYSQL, POSTGRES } from "./seed.mjs";
import * as servers from "./servers.mjs";

const [pg, my, re, mo, app] = await Promise.all([servers.postgres(POSTGRES), servers.mysql(MYSQL), servers.redis(), servers.mongo(), servers.bridge()]);
const about = { app: app.url, password: servers.PASSWORD, postgres: pg?.port, pgBin: pg?.bin, mysql: my?.port, redis: re?.port, mongo: mo?.port };
if (process.argv[2]) writeFileSync(process.argv[2], JSON.stringify(about));
console.log(about, "\nPress Ctrl+C to stop.");
setInterval(() => undefined, 1e6);
