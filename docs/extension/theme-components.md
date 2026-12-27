# Reusing a layout with components

A component gives a piece of a [desktop theme](themes.md#layouts) a name.
Use it several times with different colours, labels or widgets. Heronite
expands each use when it loads the layout. There is no script to run or
additional work on each frame.

## Build a game page

Use `api = 2` in `theme.toml`. Save this as `layouts/focus.xml` in a theme
folder. Both sections share a frame. The second gives its frame a lighter
background and puts two widgets in it.

```xml
<scroll flex="1">
  <defs>
    <component id="section" params="heading" tone="$panel" inset="18">
      <col gap="12" padding="{param.inset}" bg="{param.tone}" radius="$card">
        <text value="{param.heading}" size="18" weight="bold"/>
        <slot/>
      </col>
    </component>
  </defs>
  <col gap="16" padding="20">
    <widget id="game.title"/>
    <widget id="game.play_button" width="220"/>
    <use component="section" heading="Play history">
      <widget id="game.play_stats"/>
    </use>
    <use component="section" heading="About this game" tone="$lift" inset="24">
      <widget id="game.overview"/>
      <widget id="game.details"/>
    </use>
  </col>
</scroll>
```

Run `heronite-rs theme check my-theme --strict` with your theme's folder
in place of `my-theme`. Then open it with `heronite-rs --theme-dev my-theme`
and try changing the frame's corner radius. Both sections update together.

## Pass values and content

- Put one `<defs>` directly under the layout's root. It takes no space on
  screen. Each `<component>` inside it needs a unique `id` and a body. Use
  each definition at least once in that file. Definitions are local to
  the layout and may appear in any order.
- List required parameters in `params`, separated by spaces. Other
  attributes on the definition give optional parameters their default
  values. The example requires `heading` and defaults `inset` to `18`.
- Set parameters on `<use>` by name. Component and parameter names are
  1 to 40 lowercase ASCII letters, digits, underscores or dashes.
  `component` is reserved for the name of the component to use.
- Write `{param.name}` anywhere in an attribute value in the body.
  Substitution happens once, before Heronite checks the resulting value.
  For instance, `inset="-2"` above fails the usual padding check.
  Quotes, angle brackets and ampersands follow the normal XML escaping
  rules. Passing `&lt;divider/&gt;` as a heading displays literal text.
- Place one empty `<slot/>` where the children of `<use>` belong. An empty
  call inserts nothing in the slot. A component that takes no children
  can omit the slot.

## Compose components

Add this second definition to the same `<defs>` to make a section that
always starts with the selected game's overview.

```xml
<component id="summary" params="label" detail="game.details">
  <use component="section" heading="{param.label}">
    <widget id="game.overview"/>
    <widget id="{param.detail}"/>
    <slot/>
  </use>
</component>
```

Replace the last `<use>` on the example page with the following call.

```xml
<use component="summary" label="About this game" detail="game.quick_facts">
  <widget id="game.links"/>
</use>
```

The content passed through a slot sees its caller's parameters.
Here `{param.detail}` belongs to `summary`. The frame can use its own
`{param.heading}` without knowing where that heading came from.

## Validation and limits

Heronite checks the expanded layout, including all conditional branches.
Widgets still have to belong to their layout, shell controls must remain
present, and referenced theme images must exist. A component can use
another component but cannot call itself directly or through others.

Each layout can contain up to 256 resulting elements and 256 component
calls. The nesting limit of 24 includes `<use>` and `<slot/>` on the
expansion path. Both the XML source and the expansion have a 64 KiB
budget. Forwarded parameter values count toward the expansion budget
even when they never appear on screen.
