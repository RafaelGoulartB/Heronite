function duration(minutes) {
  const h = Math.floor(minutes / 60)
  const m = minutes % 60
  if (!h) return m + " min"
  return m ? h + "h " + m + "m" : h + " h"
}

export async function onSurface({ props, state, msg }, ctx) {
  const key = props?.gameKey ?? state?.key
  const native = { surface: { kind: "widget", body: [] } }
  if (!key || msg?.action === "overview") return native

  const game = await ctx.call("games.get", { key })
  const minutes = game?.playtimeMins
  if (!Number.isSafeInteger(minutes) || minutes <= 0) return native

  let step = state?.step ?? 10
  if (msg?.action === "step") step = step === 10 ? 25 : 10
  const goal = (Math.floor(minutes / (60 * step)) + 1) * (60 * step)
  return {
    state: { key, step },
    surface: {
      kind: "widget",
      actions: [
        { type: "button", icon: "refresh", label: "Refresh playtime", action: "refresh" },
        { type: "button", icon: "undo", label: "Show game overview", action: "overview" }
      ],
      body: [
        {
          type: "layout", direction: "row", minItemWidth: 124, gap: 8,
          children: [
            { type: "stat", label: "Played", value: duration(minutes) },
            { type: "stat", label: "Next goal", value: duration(goal), tone: "accent" },
            { type: "stat", label: "Remaining", value: duration(goal - minutes) }
          ]
        },
        { type: "progress", value: minutes / goal },
        { type: "button", action: "step", label: "Use " + (step === 10 ? 25 : 10) + " h milestones" }
      ]
    }
  }
}
