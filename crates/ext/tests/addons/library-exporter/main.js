// Library Exporter: a dialog to pick the format, then the whole library
// (read in pages) written as CSV, JSON or HTML and saved where the user
// chooses. Nothing is sent anywhere.
//
// A dialog's step has 50 ms of work at a time (Heronite's guide, "Limits"):
// the rows are made and written a block at a time, with a pause between
// blocks, so a library of any size exports.

const PAGE = 500;
/** Games handled between two pauses (well within a step's 50 ms). */
const BLOCK = 1000;
const NOT_PLAYED = "not-played";
const FORMATS = {
  csv: { label: "CSV (spreadsheets)", ext: "csv" },
  json: { label: "JSON (other programs)", ext: "json" },
  html: { label: "HTML (a page to read or print)", ext: "html" },
};
const PROJECTION = ["status", "categories", "platforms", "rating", "playtimeMins"];
/** Store ids as people know them (others are shown as they are). */
const STORES = {
  steam: "Steam",
  epic: "Epic Games",
  gog: "GOG",
  amazon: "Amazon",
  xbox: "Xbox",
  ea: "EA",
  ubisoft: "Ubisoft",
  battlenet: "Battle.net",
  rockstar: "Rockstar",
  itch: "itch.io",
  emulator: "Emulator",
  local: "Local",
};

/** A pause: the next block runs in a step of its own. */
const pause = () => new Promise((resolve) => setTimeout(resolve, 0));

/** `fn` over `items` a block at a time, pausing between blocks. */
async function inBlocks(items, fn) {
  const out = [];
  for (let i = 0; i < items.length; i += BLOCK) {
    if (i > 0) await pause();
    for (const item of items.slice(i, i + BLOCK)) out.push(fn(item));
  }
  return out;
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
    const next = { format: FORMATS[format] ? format : "csv", onlyInstalled, note: null };
    return frame(next);
  }

  const s = { ...state };
  switch (msg?.action) {
    case "format":
      if (FORMATS[msg.value]) s.format = msg.value;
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
        await ctx.call("log.warn", { message: `export: ${e}` });
        return frame({ ...s, note: { tone: "danger", text: `The library could not be exported: ${oneLine(e)}` } });
      }
    default:
      return frame(s);
  }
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

// Reads every game (in pages), writes the file and asks where to save it.
async function exportNow(s, ctx) {
  const filter = s.onlyInstalled ? { installed: true } : {};
  const seen = new Set();
  const games = [];
  for (let offset = 0; ; offset += PAGE) {
    const page = await ctx.call("games.query", { filter, projection: PROJECTION, limit: PAGE, offset });
    // A game is listed once, even if the library changes while it is read.
    for (const g of page) {
      if (!seen.has(g.key)) {
        seen.add(g.key);
        games.push(g);
      }
    }
    if (page.length === 0 || page.length < PAGE) break;
  }
  const statuses = Object.fromEntries((await ctx.call("games.statuses", {})).map((st) => [st.id, st.name]));

  // As Heronite shows them: a game with no status, or one no longer
  // defined, is "Not Played".
  const rows = await inBlocks(games, (g) => {
    const statusId = g.status && statuses[g.status] ? g.status : NOT_PLAYED;
    return {
      key: g.key,
      title: g.title,
      store: STORES[g.store] ?? g.store,
      platforms: g.platforms ?? [],
      status: statuses[statusId] ?? "",
      statusId,
      categories: g.categories ?? [],
      favourite: !!g.favourite,
      installed: !!g.installed,
      rating: g.rating ?? null,
      playtimeMins: g.playtimeMins ?? null,
      hoursPlayed: g.playtimeMins != null ? Math.round((g.playtimeMins / 60) * 10) / 10 : null,
    };
  });
  // By title, accents and letter case aside: folded keys sorted natively.
  await pause();
  const keys = await inBlocks(rows.map((r, i) => [r, i]), ([r, i]) => `${sortKey(r.title)}\u0000${String(i).padStart(7, "0")}`);
  await pause();
  keys.sort();
  const sorted = keys.map((k) => rows[Number(k.slice(k.lastIndexOf("\u0000") + 1))]);

  const day = localDay();
  await pause();
  const text = s.format === "json" ? await toJson(sorted) : s.format === "html" ? await toHtml(sorted, day) : await toCsv(sorted);
  const saved = await ctx.call("files.saveAs", {
    suggestedName: `heronite-library-${day}.${FORMATS[s.format].ext}`,
    text,
    filters: [FORMATS[s.format].ext],
  });
  if (!saved) return frame({ ...s, note: null }); // The user cancelled the dialog.
  await ctx.call("ui.notify", { title: "Library exported", message: `${sorted.length} games saved to ${saved.name}` });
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

// With a byte-order mark, so spreadsheet programs read accents right.
async function toCsv(rows) {
  const lines = await inBlocks(rows, (r) => COLUMNS.map(([, f]) => csvCell(f(r))).join(","));
  return "﻿" + [COLUMNS.map(([h]) => h).join(","), ...lines].join("\r\n") + "\r\n";
}

// For other programs: ids as well as names, minutes as well as hours.
async function toJson(rows) {
  const games = await inBlocks(rows, (r) => "    " + JSON.stringify(r));
  const head = `{\n  "format": "heronite-library",\n  "version": 1,\n  "exportedAt": ${JSON.stringify(new Date().toISOString())},\n  "games": [\n`;
  return head + games.join(",\n") + "\n  ]\n}\n";
}

function esc(s) {
  return String(s).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
}

async function toHtml(rows, day) {
  const head = COLUMNS.map(([h]) => `<th>${esc(h)}</th>`).join("");
  const body = await inBlocks(rows, (r) => `<tr>${COLUMNS.map(([, f]) => `<td>${esc(f(r))}</td>`).join("")}</tr>`);
  const hours = Math.round(rows.reduce((t, r) => t + (r.hoursPlayed ?? 0), 0));
  return `<!doctype html>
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
<p>${rows.length} games · ${hours} hours played · exported ${esc(day)} from Heronite</p>
<table><thead><tr>${head}</tr></thead><tbody>
${body.join("\n")}
</tbody></table>
</body></html>
`;
}
