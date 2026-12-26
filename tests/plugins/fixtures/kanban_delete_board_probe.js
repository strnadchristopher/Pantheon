// Behavioral probe for the dashboard's task deletes: takes withBoard, deleteTask and deleteSelected from
// the shipped bundle (no build step — the bundle IS the source), confirms each dialog, and prints the
// requests they send as JSON. Run via: node kanban_delete_board_probe.js <path-to-bundle>
const fs = require("fs");
const src = fs.readFileSync(process.argv[2], "utf8");

// The text from `marker` through the bracket that closes the first `open` after it.
function take(marker, open, close) {
  const start = src.indexOf(marker);
  if (start === -1) { console.error(`${marker} not found in bundle`); process.exit(1); }
  let depth = 0;
  for (let end = src.indexOf(open, start); end < src.length; end++) {
    if (src[end] === open) depth++;
    else if (src[end] === close && --depth === 0) return src.slice(start, end + 1);
  }
  console.error(`${marker} is not closed`);
  process.exit(1);
}

const sent = [];
const scope = {
  API: "/api", board: "side", selectedIds: new Set(["t2", "t3"]), t: null, FALLBACK_TRASH: {},
  tx: (_t, _key, text) => text,
  useCallback: (fn) => fn,
  kanbanDialogs: { request: () => Promise.resolve({ confirmed: true }) },
  SDK: { fetchJSON: (url, init) => { sent.push([init.method, url]); return Promise.resolve({}); } },
  loadBoard() {}, setSelectedIds() {},
  setError(message) { console.error(message); process.exit(1); },
};
const body = [
  take("function withBoard", "{", "}"),
  take("const deleteTask = useCallback", "(", ")"),
  take("const deleteSelected = useCallback", "(", ")"),
  "return { deleteTask, deleteSelected };",
].join(";\n");
const actions = new Function(...Object.keys(scope), body)(...Object.values(scope));

actions.deleteTask("t1");
actions.deleteSelected(2);
setTimeout(() => console.log(JSON.stringify(sent)), 20);
