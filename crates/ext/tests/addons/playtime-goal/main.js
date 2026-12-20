const GOAL = 100 * 60;
let request = 0;

async function update(ctx, gameKey, inspect = false) {
  const current = ++request;
  if (!gameKey) return;
  const game = await ctx.call("games.get", { key: gameKey });
  if (current !== request) return;

  // Missing playtime is unknown. A real zero is a game we have yet to start.
  const minutes = game?.playtimeMins;
  const known = Number.isSafeInteger(minutes) && minutes >= 0;
  const remaining = known ? Math.max(0, GOAL - minutes) : null;
  let goal = null;
  if (known) {
    if (!remaining) goal = { tone: "success", text: "Reached" };
    else if (!minutes) goal = { tone: "muted", text: "Not started" };
    else goal = { tone: "info", text: "In progress" };
  }
  await ctx.call("data.setMany", { games: { [gameKey]: { goal, remaining } } });
  if (inspect && known && current === request) {
    const elapsed = `${Math.floor(minutes / 60)} h ${minutes % 60} min`;
    await ctx.call("ui.notify", { title: game.title, message: `${elapsed} / 100 h · ${goal.text}` });
  }
}

export async function onEvent({ name, payload }, ctx) {
  if (name === "selection.changed") await update(ctx, payload.keys[0]);
  if (name === "library.loaded") {
    const current = request;
    const { keys } = await ctx.call("games.selected");
    if (current === request && keys.length === 1) await update(ctx, keys[0]);
  }
}

export async function onCommand({ command, args }, ctx) {
  if (command === "inspect" && args?.gameKey) await update(ctx, args.gameKey, true);
}
