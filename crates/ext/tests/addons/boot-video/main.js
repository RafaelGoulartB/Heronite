// Boot Video: answers Heronite's boot moment with a full-window overlay
// that plays the video chosen for that mode, and closes it when the video
// ends, cannot play, or is skipped.

async function setting(ctx, key) {
  return await ctx.call("settings.get", { key });
}

// The video for `mode` ("console" or "desktop"): the file chosen in the
// settings (a handle Heronite granted); null when none is chosen.
async function videoFor(ctx, mode) {
  const chosen = await setting(ctx, mode === "console" ? "consoleVideo" : "desktopVideo");
  return chosen ? `handle:${chosen}` : null;
}

export async function onSurface({ surface, phase, props, msg }, ctx) {
  if (surface !== "intro") return { effects: [{ effect: "close" }] };

  if (phase === "open") {
    const src = await videoFor(ctx, props?.mode === "console" ? "console" : "desktop");
    if (!src) return { effects: [{ effect: "close" }] };
    const sound = (await setting(ctx, "sound")) !== false;
    const skippable = (await setting(ctx, "skippable")) !== false;
    return {
      surface: {
        kind: "overlay",
        dismissible: skippable,
        body: [{ type: "video", id: "intro", src, fit: "cover", muted: !sound, onEnd: "ended" }],
      },
    };
  }

  // The video ended or could not play: the app shows.
  if (msg?.action === "ended") {
    if (msg.error) await ctx.call("log.info", { message: `intro video: ${msg.error}` });
    return { effects: [{ effect: "close" }] };
  }
  return {};
}
