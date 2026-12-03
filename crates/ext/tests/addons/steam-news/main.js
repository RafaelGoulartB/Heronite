// Steam News: a widget on a game's page with its latest Steam announcements
// (asked of Steam's public news API by the game's Steam app id), and an
// "Updated" badge on the cards of installed games patched lately, kept
// current by a background check of a few games at a time.
//
// What is kept:
//   storage.game "news"  a game's last answer, so its page opens at once
//   storage "checks"     { [gameKey]: { appId, at, last } } of the installed
//                        games checked: when, and their last update's date
//   data "updated"       a game's badge (published again at every start)
//   data "status"        the "Last check" line of the settings

const API = "https://api.steampowered.com/ISteamNews/GetNewsForApp/v2/";
/** News asked of Steam, before "only updates" filters them. */
const FETCH = 8;
/** A page asks Steam again after this. */
const FRESH_MS = 3 * 3600e3;
/** The background check asks a game again after this. */
const STALE_MS = 12 * 3600e3;
/** Games one background run checks (at most), and how long it may take. */
const PER_TICK = 25;
const TICK_MS = 240e3;
/** What "Check now" may take: its command has 30 seconds. */
const CHECK_NOW_MS = 25e3;
const DAY_MS = 86400e3;
const PAGE = 500;

const EMPTY = { surface: { kind: "widget", body: [] } };

// ---------------------------------------------------------------- Steam

function newsUrl(appId) {
  // Whole posts (maxlength=0): their paragraphs are marked, a cut one's are not.
  const q = `appid=${encodeURIComponent(appId)}&count=${FETCH}&maxlength=0&feeds=steam_community_announcements&format=json`;
  return `${API}?${q}`;
}

/** The answer's news, or `null` when it is not one. */
function parseNews(body) {
  let data;
  try {
    data = JSON.parse(body);
  } catch {
    return null;
  }
  const raw = data?.appnews?.newsitems;
  if (!Array.isArray(raw)) return null;
  return raw.slice(0, FETCH).map((n) => ({
    gid: String(n.gid ?? ""),
    title: clip(clean(n.title), 110) || "Untitled",
    date: Number(n.date) || 0,
    snippet: clip(clean(n.contents), 260),
    update: isUpdate(n),
    url: `https://store.steampowered.com/news/app/${encodeURIComponent(n.appid)}/view/${encodeURIComponent(n.gid)}`,
  }));
}

/** Patch notes, or a title that reads like an update ("Update 12.5", "Hotfix"). */
function isUpdate(n) {
  if (Array.isArray(n.tags) && n.tags.includes("patchnotes")) return true;
  const title = String(n.title ?? "");
  return /\b(update|patch|hotfix|hot-fix|changelog)\b/i.test(title) || /\bv?\d+\.\d+(\.\d+)*\b/.test(title);
}

/** Steam's BBCode tags (a bracket that is not one stays: "[ MAPS ]"). */
const TAG = /\[\/?(?:b|i|u|s|strike|spoiler|noparse|url|img|h[1-6]|list|olist|\*|p|quote|code|table|tr|td|th|hr|previewyoutube|video|carousel|expand|dynamiclink|emoticon)(?=[\]= ])[^\]]*\]/gi;
/** Where a paragraph, a heading or a list item ends. */
const BREAK = /\[\/?(?:p|\*|h[1-6]|list|olist|quote|code|table|tr)\]|\[hr\]|<\/?(?:p|li|ul|ol|h[1-6]|div)>|<br\s*\/?>/gi;

/**
 * A post's text on one line: markup, images and links taken out, its
 * paragraphs and list items kept apart ("Fixed this · Fixed that").
 */
function clean(text) {
  const parts = String(text ?? "")
    .replace(/\\([[\]])/g, "$1")
    .replace(BREAK, "\n")
    .replace(TAG, " ")
    .replace(/\{STEAM_CLAN_IMAGE\}[^\s\]]*/g, " ")
    .replace(/<[^>]+>/g, " ")
    .replace(/https?:\/\/\S+/g, " ")
    .split("\n")
    .map((p) => p.replace(/\s+/g, " ").trim())
    .filter(Boolean);
  return parts.reduce((out, p) => (out === "" ? p : /[.!?:;]$/.test(out) ? `${out} ${p}` : `${out} · ${p}`), "");
}

function clip(text, max) {
  return text.length > max ? `${text.slice(0, max - 1).trimEnd()}…` : text;
}

/** The date (in seconds) of the last update among `items`, 0 if none. */
function lastUpdate(items) {
  return items.reduce((last, n) => (n.update && n.date > last ? n.date : last), 0);
}

function recent(last, days, now) {
  return last > 0 && last * 1000 > now - days * DAY_MS;
}

// ------------------------------------------------------------- settings

async function readSettings(ctx) {
  const get = (key) => ctx.call("settings.get", { key });
  const [count, onlyUpdates, badges, days] = await Promise.all([get("count"), get("onlyUpdates"), get("badges"), get("days")]);
  return {
    count: Number(count) || 3,
    onlyUpdates: onlyUpdates === true,
    badges: badges !== false,
    days: Number(days) || 7,
  };
}

// ------------------------------------------------------- badges & checks

async function setBadge(ctx, gameKey, on) {
  await ctx.call("data.setGame", { gameKey, key: "updated", value: on ? true : null });
}

async function loadChecks(ctx) {
  const checks = await ctx.call("storage.get", { key: "checks" });
  return checks && typeof checks === "object" ? checks : {};
}

/** Every badge again from `checks` (at a start, when the settings change). */
async function publishAll(ctx, checks, s, now) {
  for (const [gameKey, c] of Object.entries(checks)) {
    await setBadge(ctx, gameKey, s.badges && recent(c.last, s.days, now));
  }
  await publishStatus(ctx, checks, s, now);
}

async function publishStatus(ctx, checks, s, now) {
  const all = Object.values(checks);
  let value;
  if (!s.badges) {
    value = { tone: "muted", text: "Badges are off: news shows on each game's page only." };
  } else if (all.length === 0) {
    value = { tone: "neutral", text: "Not checked yet: the installed games are checked a few at a time in the background." };
  } else {
    const updated = all.filter((c) => recent(c.last, s.days, now)).length;
    const games = all.length === 1 ? "1 installed game" : `${all.length} installed games`;
    value = { tone: updated > 0 ? "info" : "neutral", text: `${games} on Steam checked; ${updated} updated in the last ${s.days} days.` };
  }
  await ctx.call("data.set", { key: "status", value });
}

/** The installed games that have a Steam app id. */
async function installedOnSteam(ctx) {
  const out = [];
  for (let offset = 0; ; offset += PAGE) {
    const page = await ctx.call("games.query", { filter: { installed: true }, projection: [], limit: PAGE, offset });
    for (const g of page) if (g.steamAppId) out.push(g);
    if (page.length < PAGE) return out;
  }
}

/**
 * Checks up to `max` installed games within `budgetMs`, the least recently
 * checked first (only those older than STALE_MS unless `force`), and forgets
 * the games no longer installed.
 */
async function checkSome(ctx, { max, budgetMs, force }) {
  const started = Date.now();
  const s = await readSettings(ctx);
  const checks = await loadChecks(ctx);
  const games = await installedOnSteam(ctx);

  // Uninstalled since: no badge.
  const installed = new Set(games.map((g) => g.key));
  for (const key of Object.keys(checks)) {
    if (!installed.has(key)) {
      delete checks[key];
      await setBadge(ctx, key, false);
    }
  }

  const due = games
    .filter((g) => {
      const c = checks[g.key];
      return force || !c || c.appId !== g.steamAppId || started - c.at > STALE_MS;
    })
    .sort((a, b) => (checks[a.key]?.at ?? 0) - (checks[b.key]?.at ?? 0))
    .slice(0, max);

  let checked = 0;
  for (const g of due) {
    if (Date.now() - started > budgetMs) break;
    const before = checks[g.key];
    let items = null;
    try {
      const res = await ctx.call("http.get", { url: newsUrl(g.steamAppId), timeoutMs: 10000 });
      if (res.status === 200) items = parseNews(res.body);
    } catch (e) {
      await ctx.call("log.debug", { message: `${g.title}: ${e}` });
    }
    const now = Date.now();
    if (items) {
      await ctx.call("storage.game.set", { gameKey: g.key, key: "news", value: { appId: g.steamAppId, at: now, items } });
      checks[g.key] = { appId: g.steamAppId, at: now, last: lastUpdate(items) };
      checked += 1;
    } else {
      // Not asked again before STALE_MS; what was known stays.
      checks[g.key] = { appId: g.steamAppId, at: now, last: before?.appId === g.steamAppId ? before.last : 0 };
    }
    await setBadge(ctx, g.key, s.badges && recent(checks[g.key].last, s.days, now));
  }

  await saveChecks(ctx, checks);
  await publishStatus(ctx, checks, s, Date.now());
  return { checked, due: due.length };
}

/** `checks` saved, keeping what a game's page wrote meanwhile when newer. */
async function saveChecks(ctx, checks) {
  const now = await loadChecks(ctx);
  for (const [key, c] of Object.entries(now)) {
    if (checks[key] && c.at > checks[key].at) checks[key] = c;
  }
  await ctx.call("storage.set", { key: "checks", value: checks });
}

// ------------------------------------------------------------- handlers

export async function onEvent({ name }, ctx) {
  if (name !== "startup" && name !== "settings.changed") return;
  await publishAll(ctx, await loadChecks(ctx), await readSettings(ctx), Date.now());
}

export async function backgroundTick(_, ctx) {
  if (!(await readSettings(ctx)).badges) return { ok: true };
  return await checkSome(ctx, { max: PER_TICK, budgetMs: TICK_MS, force: false });
}

// The settings' "Check now".
export async function onCommand({ command }, ctx) {
  if (command !== "checkNow") return { ok: false };
  const { checked, due } = await checkSome(ctx, { max: 200, budgetMs: CHECK_NOW_MS, force: true });
  if (checked < due) {
    await ctx.call("ui.notify", { message: `Checked ${checked} of ${due} games; the rest are checked in the background.` });
  }
  return { ok: true };
}

// ------------------------------------------------------------ the widget

export async function onSurface({ surface, phase, props, state, msg }, ctx) {
  if (surface !== "news") return EMPTY;
  if (phase === "open") return await open(props ?? {}, ctx);
  const s = state ?? {};
  const action = msg?.action ?? "";
  // An answer for the game shown (one for a game left behind is dropped).
  if (s.appId && action === `http:${requestId(s.appId)}`) return await received(s, msg, ctx);
  if (action === "refresh" && s.appId) return asking(s, s.items);
  return {};
}

function requestId(appId) {
  return `news-${appId}`;
}

async function open({ target, gameKey }, ctx) {
  const inConsole = target === "console";
  const game = gameKey ? await ctx.call("games.get", { key: gameKey }) : null;
  if (!game?.steamAppId) {
    // On a game's page it takes no room; console mode opened it from a row.
    return inConsole ? frame({ console: true, none: true }) : EMPTY;
  }
  const s = {
    console: inConsole,
    gameKey,
    appId: game.steamAppId,
    installed: game.installed === true,
    opts: await readSettings(ctx),
  };
  const cached = await ctx.call("storage.game.get", { gameKey, key: "news" });
  const mine = cached?.appId === s.appId ? cached : null;
  if (mine && Date.now() - mine.at < FRESH_MS) {
    s.items = mine.items;
    return frame(s);
  }
  return asking(s, mine?.items ?? null);
}

/** What is known shown while Steam is asked. */
function asking(s, items) {
  const next = { ...s, items, loading: true, error: null };
  return {
    surface: widget(next),
    state: next,
    effects: [{ effect: "http", request_id: requestId(s.appId), method: "GET", url: newsUrl(s.appId) }],
  };
}

async function received(s, msg, ctx) {
  const next = { ...s, loading: false };
  const items = msg.ok ? parseNews(msg.body) : null;
  if (!items) {
    next.error = msg.ok ? "Steam answered something unexpected." : msg.status ? `Steam answered ${msg.status}.` : "Steam could not be reached.";
    return frame(next);
  }
  next.items = items;
  next.error = null;
  const now = Date.now();
  await ctx.call("storage.game.set", { gameKey: s.gameKey, key: "news", value: { appId: s.appId, at: now, items } });
  // Only installed games carry the badge (as the background check does).
  if (s.installed) {
    const checks = await loadChecks(ctx);
    checks[s.gameKey] = { appId: s.appId, at: now, last: lastUpdate(items) };
    await ctx.call("storage.set", { key: "checks", value: checks });
    await setBadge(ctx, s.gameKey, s.opts.badges && recent(checks[s.gameKey].last, s.opts.days, now));
  }
  return frame(next);
}

function frame(s) {
  return { surface: widget(s), state: s };
}

function widget(s) {
  // The refresh at the right of the section's title (nothing to refresh
  // for a game with no Steam page).
  const actions = s.appId ? [{ type: "button", label: "Refresh", icon: "refresh", action: "refresh", disabled: s.loading === true }] : [];
  return { kind: "widget", body: body(s), actions };
}

function body(s) {
  const muted = (text) => ({ type: "text", text, tone: "muted", size: "sm" });
  if (s.none) return [muted("This game has no Steam page, so there is no news for it.")];

  const shown = (s.items ?? []).filter((n) => !s.opts.onlyUpdates || n.update).slice(0, s.opts.count);
  if (shown.length === 0) {
    if (s.loading) return [muted("Reading the news from Steam…")];
    if (s.error) {
      return [muted(`Could not read the news: ${s.error}`), { type: "button", label: "Try again", action: "refresh", variant: "ghost", icon: "refresh" }];
    }
    // Nothing to tell: on a game's page it takes no room.
    if (!s.console) return [];
    return [muted(s.opts.onlyUpdates ? "No updates of this game on Steam lately." : "This game has no news on Steam.")];
  }

  const now = Date.now();
  const out = [];
  shown.forEach((n, i) => {
    if (i > 0) out.push({ type: "divider" });
    const meta = [ago(n.date, now), n.update ? "Update" : null].filter(Boolean).join(" · ");
    out.push({
      type: "stack",
      gap: "tight",
      children: [
        { type: "text", text: n.title, bold: true },
        muted(meta),
        ...(n.snippet ? [{ type: "text", text: n.snippet, size: "sm" }] : []),
        { type: "link", label: "Read on Steam", url: n.url, icon: "external-link" },
      ],
    });
  });
  out.push({ type: "link", label: "All news on Steam", url: `https://store.steampowered.com/news/app/${encodeURIComponent(s.appId)}`, icon: "news" });
  if (s.error) out.push(muted(`Could not refresh: ${s.error}`));
  return out;
}

/** "Today", "Yesterday", "3 days ago", "2 weeks ago" or the date. */
function ago(seconds, now) {
  const days = Math.floor((now - seconds * 1000) / DAY_MS);
  if (days <= 0) return "Today";
  if (days === 1) return "Yesterday";
  if (days < 14) return `${days} days ago`;
  if (days < 60) return `${Math.floor(days / 7)} weeks ago`;
  const d = new Date(seconds * 1000);
  const months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
  return `${months[d.getUTCMonth()]} ${d.getUTCDate()}, ${d.getUTCFullYear()}`;
}
