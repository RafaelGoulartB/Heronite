// Leave search and unrelated filters alone. Each action runs on an
// explicit user gesture. No permission to read game records is needed.
const views = {
  resume: { mode: "focus", list: "rows", sort: "lastPlayed", group: "none", descending: false },
  gallery: { mode: "grid", sort: "title", group: "none", descending: false },
  year: { mode: "grid", sort: "releaseDate", group: "none", descending: false }
}

export async function onEvent({ name, payload }, ctx) {
  const view = name === "view.changed" ? payload : await ctx.call("app.view", {})
  if (view) await ctx.call("data.set", { key: "grid", value: view.mode === "grid" })
}

export async function onCommand({ command }, ctx) {
  if (command === "resume") await ctx.call("app.setView", views.resume)
}

export async function onSurface({ msg }, ctx) {
  const { operations, desktopActions } = await ctx.call("app.capabilities", {})
  if (!operations.includes("app.setView")) return { surface: { kind: "widget", body: [] } }

  const pt = (await ctx.call("app.info", {})).language.startsWith("pt")
  const tools = [
    ["resume", "clock", pt ? "Jogados recentemente" : "Recently played"],
    ["gallery", "grid", pt ? "Capas de A a Z" : "Covers A to Z"],
    ["year", "calendar", pt ? "Lançamentos" : "Release dates"]
  ]
  if (desktopActions.includes("nav.stats")) {
    tools.push(["stats", "activity", pt ? "Estatísticas" : "Statistics"])
  }
  if (tools.some(([id]) => id === msg?.action)) {
    if (msg.action === "stats") await ctx.call("app.runAction", { id: "nav.stats" })
    else await ctx.call("app.setView", views[msg.action])
  }

  const children = tools.map(([action, icon, label]) => ({ type: "button", action, icon, label }))
  return {
    surface: {
      kind: "widget",
      body: [{ type: "layout", direction: "row", wrap: true, gap: 8, children }]
    }
  }
}
