const API = "https://api.steampowered.com/ISteamUserStats/GetNumberOfCurrentPlayers/v1/";
let displayed;
let request = 0;

// Publish and clear a reading and its timestamp in the same snapshot.
function publish(ctx, gameKey, players) {
  const updated = players === null ? null : new Date().toISOString();
  return ctx.call("data.setMany", { games: { [gameKey]: { players, updated } } });
}

async function load(ctx, gameKey, force = false) {
  // The first selection can also arrive with library.loaded.
  if (!force && gameKey && gameKey === displayed) return;
  const current = ++request;
  // Keep only the current reading, including when switching to a non-Steam game.
  if (displayed) {
    const previous = displayed;
    displayed = undefined;
    await publish(ctx, previous, null);
    if (current !== request) return;
  }
  if (!gameKey) return;
  const game = await ctx.call("games.get", { key: gameKey });
  // Games from other stores can have a Steam id in their metadata.
  if (current !== request || game?.store !== "steam" || !/^[1-9]\d*$/.test(game.steamAppId)) return;

  let count;
  try {
    // Leave time for the host calls within the event's three seconds.
    const reply = await ctx.call("http.get", { url: `${API}?appid=${game.steamAppId}`, timeoutMs: 1800 });
    if (reply.status !== 200) return;
    const data = JSON.parse(reply.body)?.response;
    if (data?.result !== 1) return;
    count = data.player_count;
  } catch {
    return;
  }
  // A manual refresh can overtake a selection's request.
  if (current === request && Number.isSafeInteger(count) && count >= 0) {
    displayed = gameKey;
    await publish(ctx, gameKey, count);
  }
}

export async function onEvent({ name, payload }, ctx) {
  if (name === "selection.changed") await load(ctx, payload.keys[0]);
  if (name === "library.loaded") {
    const current = request;
    const { keys } = await ctx.call("games.selected");
    if (current === request && keys.length === 1) await load(ctx, keys[0]);
  }
}

export async function onCommand({ command, args }, ctx) {
  // Both the row and the command palette supply the game to refresh.
  if (command === "refresh" && args?.gameKey) await load(ctx, args.gameKey, true);
}
