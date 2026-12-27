// This command also works when picked directly in the command palette.
export async function onCommand({ args }, ctx) {
  const pt = (await ctx.call("app.info", {})).language.startsWith("pt")
  const source = await ctx.call("ui.choose", {
    title: pt ? "De onde vêm os jogos?" : "Where are your games?",
    items: [
      { id: "file", label: pt ? "Adicionar um jogo" : "Add one game",
        description: pt ? "Usar o formulário do Heronite" : "Use the Heronite form" },
      { id: "folder", label: pt ? "Procurar em uma pasta" : "Scan a folder",
        description: pt ? "Importar vários jogos juntos" : "Import several games at once" },
      { id: "steam", label: pt ? "Abrir o Steam" : "Open Steam",
        description: pt ? "Ver os jogos da loja" : "Browse games from the store" }
    ]
  })

  // When replacing Add game, ask Heronite to continue with the original form.
  if (source === "file" && args?.action === "library.add") return { handled: false }
  if (source) {
    const id = { file: "library.add", folder: "library.scanFolder", steam: "nav.steam" }[source]
    await ctx.call("app.runAction", { id })
  }
  // Cancelling is a deliberate choice too.
  return { handled: true }
}
