function duration(minutes, pt) {
  const h = Math.floor(minutes / 60)
  const m = minutes % 60
  if (!h) return m + " min"
  if (pt) return h + "h" + (m ? " " + m + "min" : "")
  return m ? h + "h " + m + "m" : h + " h"
}

export async function onSurface({ props, state, msg }, ctx) {
  const key = props?.gameKey ?? state?.key
  const native = { surface: { kind: "widget", body: [] } }
  if (!key || msg?.action === "overview") return native

  const game = await ctx.call("games.get", { key })
  const minutes = game?.playtimeMins
  if (!Number.isSafeInteger(minutes) || minutes <= 0) return native

  const info = await ctx.call("app.info", {}).catch(() => null)
  const pt = info?.language?.startsWith("pt")
  let step = state?.step ?? 10
  if (msg?.action === "step") step = step === 10 ? 25 : 10
  const goal = (Math.floor(minutes / (60 * step)) + 1) * (60 * step)
  return {
    state: { key, step },
    surface: {
      kind: "widget",
      actions: [
        { type: "button", icon: "refresh", label: pt ? "Atualizar tempo de jogo" : "Refresh playtime", action: "refresh" },
        { type: "button", icon: "undo", label: pt ? "Mostrar visão geral" : "Show game overview", action: "overview" }
      ],
      body: [
        {
          type: "layout", direction: "row", minItemWidth: 124, gap: 8,
          children: [
            { type: "stat", label: pt ? "Tempo jogado" : "Played", value: duration(minutes, pt) },
            { type: "stat", label: pt ? "Próxima meta" : "Next goal", value: duration(goal, pt), tone: "accent" },
            { type: "stat", label: pt ? "Faltam" : "Remaining", value: duration(goal - minutes, pt) }
          ]
        },
        { type: "progress", value: minutes / goal },
        { type: "button", action: "step",
          label: pt ? "Definir metas de " + (step === 10 ? 25 : 10) + "h" : "Use " + (step === 10 ? 25 : 10) + " h milestones" }
      ]
    }
  }
}
