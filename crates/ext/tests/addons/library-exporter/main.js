// Library Exporter: a dialog to pick the format, then the whole library
// (read in pages) written as CSV, JSON or HTML and saved where the user
// chooses. Nothing is sent anywhere.
//
// A dialog's turn has 50 ms of work (Heronite's guide, "Limits"): the work
// is done in slices of a few milliseconds with a pause between them. Each
// game becomes its line of the file as it is read (only text is kept, not
// the games); the lines are put in order by title, joined a slice at a
// time, and the file is made of those few dozen pieces in one join. What is
// done with is let go as it goes, and a library too large to export is
// told so, not half saved.

const PAGE = 500;
/**
 * Work between two pauses: well within a turn's 50 ms, and full, since a
 * pause (a timer) waits at least 100 ms.
 */
const SLICE_MS = 10;
/** Items done between two looks at the clock (a look is not free). */
const CLOCK_EVERY = 32;
/** Sort keys sorted natively in one turn (a few ms); more are merged runs. */
const RUN = 20000;
const NOT_PLAYED = "not-played";
/**
 * The most text a host call carries, so the most `files.saveAs` saves
 * (Heronite's guide, "Limits"): 8 MiB, of UTF-8.
 */
const MAX_SAVE = 8 * 1024 * 1024;
const FORMATS = {
  csv: { label: "CSV (spreadsheets)", ext: "csv" },
  json: { label: "JSON (other programs)", ext: "json" },
  html: { label: "HTML (a page to read or print)", ext: "html" },
};
const PROJECTION = ["status", "categories", "platforms", "rating", "playtimeMins"];
/**
 * A game's store as Heronite's Store filter names it. Heronite gives the
 * game's source (where it was imported from) or, without one, its runner
 * (legendary, gog, nile, sideload, zoom); a store extension's games
 * (`ext:<store>`) and anything else are shown as they are.
 */
const STORES = {
  steam: "Steam",
  epic: "Epic Games",
  legendary: "Epic Games",
  gog: "GOG",
  amazon: "Amazon Games",
  nile: "Amazon Games",
  xbox: "Xbox",
  zoom: "Zoom Platform",
  battlenet: "Battle.net",
  ea: "EA app",
  ubisoft: "Ubisoft Connect",
  rockstar: "Rockstar Games",
  emulator: "Emulated",
  heroic: "Heroic",
  lutris: "Lutris",
  bottles: "Bottles",
  faugus: "Faugus",
  playnite: "Playnite",
  other: "Other",
  manual: "Added manually",
  sideload: "Added manually",
};
/** The name of a game with no status, when the user's statuses lack one. */
const NOT_PLAYED_NAME = "Not Played";

/**
 * When this turn's work began: set by `newTurn()` at each pause and after
 * each host answer, so slices in a row share one clock.
 */
let turnStart = Date.now();
const newTurn = () => {
  turnStart = Date.now();
};
/** Whether this turn has had its slice of work. */
const sliceDone = () => Date.now() - turnStart >= SLICE_MS;

/** A pause: what follows runs in a turn of its own. */
const pause = () =>
  new Promise((resolve) =>
    setTimeout(() => {
      newTurn();
      resolve();
    }, 0),
  );

/**
 * `fn(item, i)` for every item, a slice at a time; `ending`, if given, is
 * called as each slice ends, before its pause (and after the last).
 */
async function inSlices(items, fn, ending) {
  for (let i = 0; i < items.length; i++) {
    fn(items[i], i);
    if ((i + 1) % CLOCK_EVERY === 0 && sliceDone()) {
      ending?.();
      await pause();
    }
  }
  ending?.();
}

// The palette's "Export library…" and the menu entry open the dialog.
export async function onCommand({ command }, ctx) {
  if (command === "export") await ctx.call("ui.openSurface", { surface: "export" });
  return { ok: true };
}

export async function onSurface({ surface, phase, state, msg }, ctx) {
  if (surface !== "export") return { effects: [{ effect: "close" }] };

  if (phase === "open") {
    const format = (await ctx.call("settings.get", { key: "format" })) ?? "csv";
    const onlyInstalled = (await ctx.call("settings.get", { key: "onlyInstalled" })) === true;
    const next = { format: Object.hasOwn(FORMATS, format) ? format : "csv", onlyInstalled, note: null };
    return frame(next);
  }

  const s = { ...state };
  switch (msg?.action) {
    case "format":
      if (Object.hasOwn(FORMATS, msg.value)) s.format = msg.value;
      return frame({ ...s, note: null });
    case "installed":
      s.onlyInstalled = msg.value === true;
      return frame({ ...s, note: null });
    case "cancel":
      return { effects: [{ effect: "close" }] };
    case "export":
      try {
        return await exportNow(s, ctx);
      } catch (e) {
        // What the export held is let go by now, so this can still answer.
        await ctx.call("log.warn", { message: `export: ${e}` });
        const text = tooLarge(e) ? TOO_LARGE[s.format] : `The library could not be exported: ${oneLine(e)}`;
        return frame({ ...s, note: { tone: "danger", text } });
      }
    default:
      return frame(s);
  }
}

/** What to try when the library does not fit (in memory, or in one file). */
const TOO_LARGE = {
  csv: "Your library is too large to export at once; try Only installed games.",
  json: "Your library is too large to export as JSON; try CSV, or Only installed games.",
  html: "Your library is too large to export as HTML; try CSV, or Only installed games.",
};

/**
 * Whether `e` is the library not fitting: the file past what can be saved,
 * the engine out of memory, the host unable to copy the file's text, or
 * that text past the most a call may carry.
 */
function tooLarge(e) {
  // The engine, out of memory even for its error, throws `null`.
  return e == null || e.tooLarge === true || /out of memory|unknown error|more than \d+ bytes/i.test(String(e.message ?? e));
}

function oneLine(e) {
  return String(e?.message ?? e).replace(/\s+/g, " ").slice(0, 200);
}

function frame(s) {
  return {
    surface: {
      kind: "dialog",
      title: "Export library",
      width: "narrow",
      body: [
        {
          type: "text",
          text: "Your games' titles, stores, platforms, statuses, categories, ratings and play time, in one file saved where you choose. Hidden games are left out.",
        },
        {
          type: "select",
          name: "format",
          label: "Format",
          value: s.format,
          options: Object.entries(FORMATS).map(([value, f]) => ({ value, label: f.label })),
          onChange: "format",
        },
        { type: "checkbox", name: "installed", label: "Only installed games", checked: s.onlyInstalled, onChange: "installed" },
        ...(s.note ? [{ type: "banner", tone: s.note.tone, text: s.note.text }] : []),
      ],
      footer: [
        { type: "button", label: "Cancel", action: "cancel", variant: "ghost" },
        { type: "button", label: "Export", action: "export", variant: "primary", icon: "download" },
      ],
    },
    state: s,
  };
}

/** A title folded for sorting: accents and letter case aside. */
function sortKey(title) {
  return String(title).normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();
}

/**
 * Every game the filter lets through (read in pages) as its `line`, with
 * its sort key (its title folded, then its place, so equal titles keep
 * their order) and the hours played of them all.
 */
async function readLines(filter, line, ctx) {
  // A Map: an id is only ever a status ("constructor" is not a function).
  const statuses = new Map((await ctx.call("games.statuses", {})).map((st) => [st.id, st.name]));
  newTurn();
  const seen = new Set();
  const lines = [];
  const keys = [];
  let played = 0;
  for (let offset = 0; ; offset += PAGE) {
    const page = await ctx.call("games.query", { filter, projection: PROJECTION, limit: PAGE, offset });
    newTurn();
    // A game is listed once, even if the library changes while it is read.
    await inSlices(page, (g) => {
      if (seen.has(g.key)) return;
      seen.add(g.key);
      const row = rowOf(g, statuses);
      // The folded title, then the line's place: \u0000 sorts before any
      // character, so a title sorts before longer ones it begins, and the
      // place (zero-padded, so it sorts as a number) keeps equal titles in
      // the order read and says which line the key is for.
      keys.push(`${sortKey(row.title)}\u0000${String(lines.length).padStart(7, "0")}`);
      lines.push(line(row));
      played += row.hoursPlayed ?? 0;
    });
    if (page.length === 0 || page.length < PAGE) break;
  }
  return { lines, keys, hours: Math.round(played) };
}

/** A game as it is written, as Heronite shows it. */
function rowOf(g, statuses) {
  // A game with no status, or one no longer defined, is "Not Played".
  const statusId = g.status && statuses.has(g.status) ? g.status : NOT_PLAYED;
  return {
    key: g.key,
    title: g.title,
    store: Object.hasOwn(STORES, g.store) ? STORES[g.store] : g.store,
    platforms: g.platforms ?? [],
    status: statuses.get(statusId) || NOT_PLAYED_NAME,
    statusId,
    categories: g.categories ?? [],
    favourite: !!g.favourite,
    installed: !!g.installed,
    rating: g.rating ?? null,
    playtimeMins: g.playtimeMins ?? null,
    hoursPlayed: g.playtimeMins != null ? Math.round((g.playtimeMins / 60) * 10) / 10 : null,
  };
}

/**
 * `keys` sorted (by UTF-16 code units, as `sort()` does): a run of RUN at a
 * time natively, each in a turn of its own, then the runs merged in slices.
 */
async function sortKeys(keys) {
  let runs = [];
  for (let i = 0; i < keys.length; i += RUN) {
    await pause();
    runs.push(keys.slice(i, i + RUN).sort());
  }
  while (runs.length > 1) {
    const next = [];
    for (let i = 0; i < runs.length; i += 2) next.push(i + 1 < runs.length ? await merge(runs[i], runs[i + 1]) : runs[i]);
    runs = next;
  }
  return runs[0] ?? [];
}

/** Sorted `a` and `b` as one sorted list, a slice at a time. */
async function merge(a, b) {
  const out = new Array(a.length + b.length);
  let i = 0;
  let j = 0;
  for (let k = 0; k < out.length; k++) {
    out[k] = j >= b.length || (i < a.length && a[i] < b[j]) ? a[i++] : b[j++];
    if ((k + 1) % CLOCK_EVERY === 0 && sliceDone()) await pause();
  }
  return out;
}

/**
 * `lines` in the order of their sorted keys (each ends with its line's
 * place), `sep` between them, joined a slice at a time: the strings those
 * slices made. Each line and key is let go once used.
 */
async function inOrder(lines, keys, sep) {
  const out = [];
  let slice = [];
  await inSlices(
    keys,
    (k, i) => {
      const at = Number(k.slice(k.lastIndexOf("\u0000") + 1));
      slice.push(i > 0 && sep ? sep + lines[at] : lines[at]);
      lines[at] = null;
      keys[i] = null;
    },
    () => {
      if (slice.length > 0) out.push(slice.join(""));
      slice = [];
    },
  );
  return out;
}

// Reads every game, writes the file and asks where to save it.
async function exportNow(s, ctx) {
  const writer = WRITERS[s.format];
  let { lines, keys, hours } = await readLines(s.onlyInstalled ? { installed: true } : {}, writer.line, ctx);
  const count = lines.length;

  // By title, accents and letter case aside: the folded keys sorted.
  keys = await sortKeys(keys);
  let body = await inOrder(lines, keys, writer.sep);
  lines = keys = null;

  const day = localDay();
  let parts = writer.file(body, { count, hours, day });
  body = null;
  // A character is at least a byte: past this, the file cannot be saved,
  // so it is not joined. (A file just under it with many accents can still
  // be past it in bytes: the host's refusal is told the same way.)
  if (parts.reduce((n, p) => n + p.length, 0) > MAX_SAVE) throw Object.assign(new Error("the file is too large to save"), { tooLarge: true });
  // The file in one join, of the few dozen pieces the slices made, and
  // handed over in a turn of its own (the host copies it out then).
  await pause();
  const text = parts.join("");
  parts = null;
  await pause();
  const saved = await ctx.call("files.saveAs", {
    suggestedName: `heronite-library-${day}.${FORMATS[s.format].ext}`,
    text,
    filters: [FORMATS[s.format].ext],
  });
  if (!saved) return frame({ ...s, note: null }); // The user cancelled the dialog.
  await ctx.call("ui.notify", { title: "Library exported", message: `${count} games saved to ${saved.name}` });
  return { effects: [{ effect: "close" }] };
}

/** Today on this computer's clock, YYYY-MM-DD. */
function localDay() {
  const d = new Date();
  const two = (n) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}`;
}

const COLUMNS = [
  ["Title", (r) => r.title],
  ["Store", (r) => r.store],
  ["Platforms", (r) => r.platforms.join("; ")],
  ["Status", (r) => r.status],
  ["Categories", (r) => r.categories.join("; ")],
  ["Favourite", (r) => (r.favourite ? "yes" : "")],
  ["Installed", (r) => (r.installed ? "yes" : "")],
  ["Rating (1–5)", (r) => (r.rating ?? "")],
  ["Hours played", (r) => (r.hoursPlayed ?? "")],
];

/**
 * A CSV cell: quoted when it must be, and a text that a spreadsheet would
 * take for a formula (`=`, `+`, `-`, `@`, a tab or a return first) kept as
 * text with a leading `'`.
 */
function csvCell(v) {
  let s = String(v);
  if (typeof v === "string" && /^[=+\-@\t\r]/.test(s)) s = `'${s}`;
  return /[",\r\n]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s;
}

// Each format: a game's line, what goes between two lines, and the file's
// pieces around its body (joined once by the caller).

// With a byte-order mark, so spreadsheet programs read accents right.
function csvLine(r) {
  return `${COLUMNS.map(([, f]) => csvCell(f(r))).join(",")}\r\n`;
}

function csvFile(body) {
  return [`\uFEFF${COLUMNS.map(([h]) => h).join(",")}\r\n`, ...body];
}

// For other programs: ids as well as names, minutes as well as hours.
function jsonLine(r) {
  return `    ${JSON.stringify(r)}`;
}

function jsonFile(body) {
  const head = `{\n  "format": "heronite-library",\n  "version": 1,\n  "exportedAt": ${JSON.stringify(new Date().toISOString())},\n  "games": [\n`;
  return [head, ...body, "\n  ]\n}\n"];
}

function esc(s) {
  return String(s).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
}

function htmlLine(r) {
  return `<tr>${COLUMNS.map(([, f]) => `<td>${esc(f(r))}</td>`).join("")}</tr>\n`;
}

function htmlFile(body, { count, hours, day }) {
  const head = COLUMNS.map(([h]) => `<th>${esc(h)}</th>`).join("");
  const top = `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>My game library</title>
<style>
  body { font: 14px/1.45 system-ui, sans-serif; margin: 32px; color: #1d2230; }
  h1 { font-size: 22px; margin: 0 0 4px; } p { color: #5b6275; margin: 0 0 20px; }
  table { border-collapse: collapse; width: 100%; }
  th, td { text-align: left; padding: 7px 10px; border-bottom: 1px solid #e3e6ee; vertical-align: top; }
  th { font-size: 12px; text-transform: uppercase; letter-spacing: .04em; color: #5b6275; }
  tr:nth-child(even) td { background: #f7f8fb; }
  @media (prefers-color-scheme: dark) {
    body { background: #12151d; color: #e6e8ef; } p, th { color: #9aa1b4; }
    th, td { border-color: #262b38; } tr:nth-child(even) td { background: #171b25; }
  }
</style></head><body>
<h1>My game library</h1>
<p>${count} games · ${hours} hours played · exported ${esc(day)} from Heronite</p>
<table><thead><tr>${head}</tr></thead><tbody>
`;
  return [top, ...body, "</tbody></table>\n</body></html>\n"];
}

const WRITERS = {
  csv: { line: csvLine, sep: "", file: csvFile },
  json: { line: jsonLine, sep: ",\n", file: jsonFile },
  html: { line: htmlLine, sep: "", file: htmlFile },
};
