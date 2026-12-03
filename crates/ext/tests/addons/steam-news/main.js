// Steam News: a widget on a game's page with its latest Steam announcements
// (asked of Steam's public news API by the game's Steam app id), and an
// "Updated" badge on the cards of installed games patched lately, kept
// current by a background check of a few games at a time.
//
// What is kept:
//   storage.game "news"  { v, appId, at, items }: an installed game's last
//                        answer, so its page opens at once (news kept by an
//                        older version, another v, is asked again)
//   storage "checks"     { [gameKey]: { appId, at, last } } of the installed
//                        games checked: when, and their last update's date
//   data "updated"       a game's badge (published again at every start)
//   data "status"        the "Last check" line of the settings
//
// Limits it keeps to (see Heronite's guide, "Limits"): a widget's step has
// 50 ms of work, so a post is cut before it is cleaned; a call has 32
// requests, so a check asks at most PER_CALL games.

const API = "https://api.steampowered.com/ISteamNews/GetNewsForApp/v2/";
/** News asked of Steam, before "only updates" filters them. */
const FETCH = 8;
/** Of a post's text, what is cleaned (the snippet keeps 260 characters of it). */
const RAW_CHARS = 3000;
/** A page asks Steam again after this. */
const FRESH_MS = 3 * 3600e3;
/** The background check asks a game again after this... */
const STALE_MS = 12 * 3600e3;
/** ...and one it could not reach after this. */
const RETRY_MS = 3600e3;
/** Games one call checks at most (a call may make 32 requests). */
const PER_CALL = 25;
/** How long a background run, and "Check now" (its command has 30 s), may take. */
const TICK_MS = 240e3;
const CHECK_NOW_MS = 25e3;
/** A request's longest wait, and what a check keeps free for its last steps. */
const REQUEST_MS = 8000;
const MARGIN_MS = 1500;
const DAY_MS = 86400e3;
const PAGE = 500;
/** The kept news' version: news cleaned by older rules is asked again. */
const NEWS_V = 2;

const EMPTY = { surface: { kind: "widget", body: [] } };

// ---------------------------------------------------------------- Steam

function newsUrl(appId) {
  // Whole posts (maxlength=0): their paragraphs are marked, a cut one's are not.
  const q = `appid=${encodeURIComponent(appId)}&count=${FETCH}&maxlength=0&feeds=steam_community_announcements&format=json`;
  return `${API}?${q}`;
}

/**
 * Steam's answer as news: a list (empty when the app has none Steam will
 * show: it answers `{}`, with 403 or 404 for tools and apps that are not
 * public), or `null` when it could not be read (an error worth telling, or
 * retrying: any other 403, such as a proxy's page, is one).
 */
function newsOf(status, body) {
  if (status !== 200 && status !== 403 && status !== 404) return null;
  let data;
  try {
    data = JSON.parse(body);
  } catch {
    return null;
  }
  const none = data !== null && typeof data === "object" && !Array.isArray(data) && Object.keys(data).length === 0;
  if (status !== 200) return none ? [] : null;
  const raw = data?.appnews?.newsitems;
  if (!Array.isArray(raw)) return none ? [] : null;
  return raw.slice(0, FETCH).map((n) => ({
    gid: String(n.gid ?? ""),
    title: clip(clean(String(n.title ?? "").slice(0, 300)), 110) || "Untitled",
    date: Number(n.date) || 0,
    snippet: clip(clean(String(n.contents ?? "").slice(0, RAW_CHARS)), 260),
    update: isUpdate(n),
    url: `https://store.steampowered.com/news/app/${encodeURIComponent(n.appid)}/view/${encodeURIComponent(n.gid)}`,
  }));
}

/**
 * An update of the game people play: Steam's patch notes, or a title that
 * reads like a release ("Update 12.5", "v1.4.2", "Hotfix"); never a beta or
 * preview branch's notes.
 */
function isUpdate(n) {
  const tags = Array.isArray(n.tags) ? n.tags : [];
  // Steam's branch tags ("beta", "betachannel", "public_test"), not words
  // that hold one ("latest", "contest").
  if (tags.some((t) => /(?:^|_)(?:beta|preview|test)(?:_|channel|$)/i.test(String(t)))) return false;
  if (tags.includes("patchnotes")) return true;
  const title = String(n.title ?? "");
  return /\b(patch|hotfix|hot-fix|changelog)\b/i.test(title) || /\bupdate\s+v?\d/i.test(title) || /\bv?\d+\.\d+(\.\d+)*\b/.test(title);
}

/** Steam's BBCode tags (a bracket that is not one stays: "[ MAPS ]"). */
const TAG = /\[\/?(?:b|i|u|s|strike|spoiler|noparse|url|img|h[1-6]|list|olist|\*|p|quote|code|table|tr|td|th|hr|previewyoutube|video|carousel|expand|dynamiclink|emoticon)(?=[\]= ])[^\]]*\]/gi;
/** Where a paragraph, a heading or a list item ends. */
const BREAK = /\[\/?(?:p|\*|h[1-6]|list|olist|quote|code|table|tr)\]|\[hr\]|<\/?(?:p|li|ul|ol|h[1-6]|div)>|<br\s*\/?>/gi;
/**
 * What Heronite refuses in a frame: control and invisible characters, and
 * half an emoji (a lone surrogate, as a raw cut may leave).
 */
const INVISIBLE = /[\p{Cc}\p{Cf}\p{Cs}\p{Zl}\p{Zp}]/gu;

/**
 * A post's text on one line: markup, images, links and invisible characters
 * taken out, its paragraphs and list items kept apart ("Fixed this · Fixed
 * that").
 */
function clean(text) {
  const parts = String(text ?? "")
    .replace(/\\([[\]])/g, "$1")
    .replace(BREAK, "\n")
    .replace(TAG, " ")
    .replace(/\{STEAM_CLAN(?:_LOC)?_IMAGE\}[^\s\]]*/g, " ")
    .replace(/<[^>]+>/g, " ")
    .replace(/https?:\/\/\S+/g, " ")
    .split("\n")
    .map((p) => p.replace(INVISIBLE, " ").replace(/\s+/g, " ").replace(/ ([.,;:!?])/g, "$1").trim())
    .filter(Boolean);
  return parts.reduce((out, p) => (out === "" ? p : /[.!?:;]$/.test(out) ? `${out} ${p}` : `${out} · ${p}`), "");
}

/** `text` in at most `max` characters, cut between them (never in an emoji). */
function clip(text, max) {
  const cs = Array.from(text);
  return cs.length > max ? `${cs.slice(0, max - 1).join("").trimEnd()}…` : text;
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

/**
 * Changes the saved checks with `edit` (it gets them and changes them in
 * place), one change at a time: a page and a background check never write
 * over each other.
 */
let checksQueue = Promise.resolve();
function changeChecks(ctx, edit) {
  const run = checksQueue.then(async () => {
    const checks = await loadChecks(ctx);
    await edit(checks);
    // A full storage loses the save, not the caller's answer.
    try {
      await ctx.call("storage.set", { key: "checks", value: checks });
    } catch (e) {
      await ctx.call("log.warn", { message: `keeping the checks: ${e}` });
    }
    return checks;
  });
  checksQueue = run.catch(() => {});
  return run;
}

/** A game's news kept for its page; a full storage only loses the cache. */
async function keepNews(ctx, gameKey, value) {
  try {
    await ctx.call("storage.game.set", { gameKey, key: "news", value: { ...value, v: NEWS_V } });
  } catch (e) {
    await ctx.call("log.warn", { message: `keeping the news: ${e}` });
  }
}

/** Every badge again from `checks`, without the network. */
async function publishBadges(ctx, checks, s, now, { onlyOn = false } = {}) {
  for (const [gameKey, c] of Object.entries(checks)) {
    const on = s.badges && recent(c.last, s.days, now);
    // At a start nothing is published yet: only the badges to show.
    if (on || !onlyOn) await setBadge(ctx, gameKey, on);
  }
}

async function publishStatus(ctx, checks, s, now, failed = 0) {
  const all = Object.values(checks).filter((c) => !c.failed);
  let value;
  if (!s.badges) {
    value = { tone: "muted", text: "Badges are off: news shows on each game's page only." };
  } else if (all.length === 0) {
    // Only failed checks, if any: say so rather than "not checked".
    const tried = Object.keys(checks).length;
    const games = tried === 1 ? "1 installed game" : `${tried} installed games`;
    value =
      tried > 0
        ? { tone: "neutral", text: `${games} on Steam could not be reached; ${tried === 1 ? "it is" : "they are"} tried again within the hour.` }
        : { tone: "neutral", text: "Not checked yet: installed games are checked a few at a time, starting 30 minutes after Heronite starts." };
  } else {
    const updated = all.filter((c) => recent(c.last, s.days, now)).length;
    const games = all.length === 1 ? "1 installed game" : `${all.length} installed games`;
    const missed = failed > 0 ? ` ${failed} could not be reached; they are tried again within the hour.` : "";
    value = { tone: updated > 0 ? "info" : "neutral", text: `${games} on Steam checked; ${updated} updated in the last ${s.days} days.${missed}` };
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
 * Checks up to PER_CALL installed games within `budgetMs`, the least
 * recently checked first (only those due unless `force`), and forgets the
 * games no longer installed. A game Steam could not answer for keeps what
 * was known and is tried again within the hour.
 */
async function checkSome(ctx, { budgetMs, force }) {
  const started = Date.now();
  const left = () => budgetMs - (Date.now() - started);
  const s = await readSettings(ctx);
  const games = await installedOnSteam(ctx);
  const installed = new Set(games.map((g) => g.key));
  const known = await loadChecks(ctx);

  const waiting = games
    .filter((g) => {
      const c = known[g.key];
      if (force || !c || c.appId !== g.steamAppId) return true;
      return started - c.at > (c.failed ? RETRY_MS : STALE_MS);
    })
    .sort((a, b) => (known[a.key]?.at ?? 0) - (known[b.key]?.at ?? 0));
  const due = waiting.slice(0, PER_CALL);

  const results = {};
  let failed = 0;
  for (const g of due) {
    if (left() < REQUEST_MS + MARGIN_MS) break;
    let items = null;
    try {
      const res = await ctx.call("http.get", { url: newsUrl(g.steamAppId), timeoutMs: REQUEST_MS });
      items = newsOf(res.status, res.body);
    } catch (e) {
      await ctx.call("log.debug", { message: `${g.title}: ${e}` });
      // The call's network budget is spent: the rest waits for the next run.
      if (/budget exceeded/i.test(String(e))) break;
    }
    const now = Date.now();
    if (items) {
      await keepNews(ctx, g.key, { appId: g.steamAppId, at: now, items });
      results[g.key] = { appId: g.steamAppId, at: now, last: lastUpdate(items) };
    } else {
      failed += 1;
      const before = known[g.key];
      results[g.key] = { appId: g.steamAppId, at: now, last: before?.appId === g.steamAppId ? before.last : 0, failed: true };
    }
  }

  const checks = await changeChecks(ctx, async (checks) => {
    for (const key of Object.keys(checks)) {
      if (!installed.has(key)) {
        // Uninstalled since: no badge, and its news is not kept.
        delete checks[key];
        await setBadge(ctx, key, false);
        await ctx.call("storage.game.delete", { gameKey: key, key: "news" }).catch(() => {});
      }
    }
    for (const [key, c] of Object.entries(results)) {
      if (!checks[key] || checks[key].at <= c.at) checks[key] = c;
    }
  });
  // Every badge, so one whose update grew old goes when this runs.
  const now = Date.now();
  await publishBadges(ctx, checks, s, now);
  await publishStatus(ctx, checks, s, now, failed);
  return { checked: Object.keys(results).length - failed, waiting: waiting.length, failed };
}

// ------------------------------------------------------------- handlers

export async function onEvent({ name }, ctx) {
  if (name !== "startup" && name !== "settings.changed") return;
  const s = await readSettings(ctx);
  const checks = await loadChecks(ctx);
  const now = Date.now();
  await publishBadges(ctx, checks, s, now, { onlyOn: name === "startup" });
  await publishStatus(ctx, checks, s, now);
}

export async function backgroundTick(_, ctx) {
  if (!(await readSettings(ctx)).badges) return { ok: true };
  return await checkSome(ctx, { budgetMs: TICK_MS, force: false });
}

// The settings' "Check now".
export async function onCommand({ command }, ctx) {
  if (command !== "checkNow") return { ok: false };
  if (!(await readSettings(ctx)).badges) {
    await ctx.call("ui.notify", { message: "Badges are off: turn them on to check the installed games." });
    return { ok: true };
  }
  const { checked, waiting, failed } = await checkSome(ctx, { budgetMs: CHECK_NOW_MS, force: true });
  if (failed > 0) {
    await ctx.call("ui.notify", { message: `Checked ${checked} games; ${failed} could not be reached.` });
  } else if (checked < waiting) {
    await ctx.call("ui.notify", { message: `Checked ${checked} of ${waiting} games; the others are checked in the background.` });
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
  if (action === "refresh" && s.appId && !s.loading) return asking(s, s.items);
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
  const cached = s.installed ? await ctx.call("storage.game.get", { gameKey, key: "news" }) : null;
  // News kept by an older version is asked again, cleaned by today's rules.
  const mine = cached?.v === NEWS_V && cached.appId === s.appId ? cached : null;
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
  const items = msg.status ? newsOf(msg.status, msg.body) : null;
  if (!items) {
    next.error = msg.status ? `Steam answered ${msg.status}.` : "Steam could not be reached.";
    return frame(next);
  }
  next.items = items;
  next.error = null;
  // Only installed games are kept and carry the badge (as the background
  // check does): the cache does not grow with every page opened.
  if (s.installed) {
    const now = Date.now();
    await keepNews(ctx, s.gameKey, { appId: s.appId, at: now, items });
    const last = lastUpdate(items);
    await changeChecks(ctx, (checks) => {
      checks[s.gameKey] = { appId: s.appId, at: now, last };
    });
    await setBadge(ctx, s.gameKey, s.opts.badges && recent(last, s.opts.days, now));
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
    // The refresh beside the title tries again.
    if (s.error) return [muted(`Could not read the news: ${s.error}`)];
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
