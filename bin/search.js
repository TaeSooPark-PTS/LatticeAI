const { run } = require("./ltcai.js");

function runSearch(args) {
  return run(["search", ...args]);
}

module.exports = { runSearch };
