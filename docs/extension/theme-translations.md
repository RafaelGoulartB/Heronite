# Translating a desktop theme

API 2 themes can translate their own layout text, explicit button labels
and custom tab labels. The app picks the translation when it draws the
control, so the same package works across languages.

## Try it

Create a desktop theme and add a Focus layout.

```sh
heronite-rs theme new atlas --name Atlas --author Example
```

Save this as `atlas/layouts/focus.xml`.

```xml
<col gap="12" padding="16">
  <widget id="game.title"/>
  <widget id="game.play_button"/>
  <text value="Your library" font="display" size="18"/>
  <button action="toggle.more" label="Show more"/>
  <when expr="state.more">
    <tabs>
      <tab id="facts" label="Quick facts">
        <widget id="game.quick_facts"/>
      </tab>
      <tab id="overview" label="@overview">
        <widget id="game.overview"/>
      </tab>
    </tabs>
  </when>
</col>
```

Set the existing `api` key to `2` at the top of `atlas/theme.toml`. Append
these tables to the end of the file.

```toml
[translations.pt]
"Your library" = "Sua biblioteca"
"Show more" = "Mostrar mais"
"Quick facts" = "Resumo"

[translations.pt-BR]
"Show more" = "Ver mais"

[translations.es]
"Your library" = "Tu biblioteca"
"Show more" = "Mostrar más"
"Quick facts" = "Resumen"
```

Run `heronite-rs theme check atlas --strict`. In Brazilian Portuguese, the
button reads **Ver mais**. The heading and custom tab use **Sua biblioteca**
and **Resumo** from the Portuguese table. The app translates the built-in
`@overview` tab using its own language files.

## How matching works

- Heronite tries the interface locale, then its base language, then the
  original text. It makes this choice independently for each label.
- Use two or three ASCII letters for the language and an optional two-letter
  region. `PT_br` and `pt-BR` name the same locale. Define it only once.
  A table for a future language has no effect until the interface uses it.
- Match the exact text, including capitalization and punctuation. Leading
  and trailing spaces are trimmed for matching and in translations.
  For [components](theme-components.md), use the final literal after
  parameter substitution. For example, translate `Quick facts` if a
  component receives that string as its label.
- A translation is a single line of plain text. Heronite looks it up once.
  Keys and translations cannot be blank, start with `@`, contain braces,
  or include control characters or invisible formatting.
- Leave templates, extension placeholders, ids, actions, and conditions
  unchanged. Keep a translated heading in a separate `<text value="…"/>`
  next to a dynamic `<text template="{game.title}"/>`. A button with no
  explicit label keeps its native wording. An extension command always
  supplies its own name and icon.

## Limits and checks

| Literal | Maximum characters |
| --- | ---: |
| `<text value="…"/>` | 120 |
| `<button label="…"/>` | 80 |
| `<tab label="…">` | 40 |

If the same text appears in multiple controls, its shortest limit applies
in every language. The package checker looks across every layout, including
inactive branches. It rejects unused translation keys, duplicate keys after
trimming and duplicate locale names after normalization.

Use up to 16 locale tables with up to 400 entries each. The existing 64 KiB
limit on `theme.toml` still applies. The `translations` section of
`heronite-rs theme capabilities` lists these string and table limits.
