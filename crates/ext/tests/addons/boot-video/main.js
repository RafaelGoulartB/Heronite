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
    return {
      surface: {
        // Always skippable: a long video never keeps Heronite away.
        kind: "overlay",
        dismissible: true,
        // All of the video, with bars where its shape is not the window's.
        body: [{ type: "video", id: "intro", src, muted: !sound, onEnd: "ended" }],
      },
    };
  }

  // The video ended or could not play: the app shows (saying why it did
  // not play, rather than a black flash and nothing).
  if (msg?.action === "ended") {
    if (!msg.error) return { effects: [{ effect: "close" }] };
    await ctx.call("log.info", { message: `intro video: ${msg.error}` });
    const message = "Boot Video: the video could not play. Is ffmpeg installed, and is the file still there?";
    return { effects: [{ effect: "toast", message, tone: "warning" }, { effect: "close" }] };
  }
  return {};
}
