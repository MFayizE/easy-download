// Preloaded by `npm run lint:firefox` only. web-ext's HTML parser (cheerio-select 2, css-select 5)
// imports `isTag` from domutils. package.json overrides domutils to 4.x, which fixes
// GHSA-42h4-gpjh-8xhf and GHSA-67qx-9g9r-35qr but no longer has that export, so it is added back
// here. Remove this file and the override when cheerio uses domutils 4 itself.
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const { isTag } = require("domhandler");
const file = require.resolve("domutils");
const domutils = require(file);
require.cache[file].exports = { ...domutils, isTag };
