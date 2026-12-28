# Heronite for Nix and NixOS (see README.md beside this file). Built from the
# checkout it sits in (flake.nix calls it), and written as a plain
# `callPackage` derivation so it can go to nixpkgs as is: there, `src` becomes
# a `fetchFromGitHub` of the release tag and `cargoLock` a `cargoHash`.
{
  lib,
  rustPlatform,
  pkg-config,
  makeBinaryWrapper,
  wrapGAppsHook3,
  desktop-file-utils,
  appstream-glib,
  zstd,

  # Linked by the app.
  udev,
  libxcb,
  libx11,
  libxkbcommon,
  wayland,
  fontconfig,
  freetype,
  sqlite,
  vulkan-loader,

  # The Epic Games and Xbox sign-in windows (WebKitGTK).
  gtk3,
  webkitgtk_4_1,
  libsoup_3,
  glib-networking,

  # Run by the app (found on PATH).
  bubblewrap,
  xdg-utils,
  vulkan-tools,
  p7zip,
  cabextract,
  unzip,
  gnutar,
  curl,

  # The stores' tools. Without them the app downloads its own copies, which do
  # not run on NixOS.
  umu-launcher,
  legendary-gl,
  gogdl,
  nile,
  fuse-overlayfs,
  rclone,
  innoextract,
  winetricks,
  ludusavi,
  comet-gog,
  butler,

  # Programs built for other distributions.
  steam,
  writeShellScript,

  # The names of the graphics cards.
  hwdata,

  # heronite-epic-login, the WebKitGTK window that logs in to Epic Games, GOG
  # and Amazon Games. Without it the app offers the login in the browser.
  withEpicLogin ? true,
  # umu, legendary, gogdl, nile, comet, butler, rclone, Ludusavi... on the
  # app's PATH.
  withStoreTools ? true,
  # Runs prebuilt programs (native games, emulators, Wine) with the loader,
  # the /bin/bash and the libraries of the usual distributions.
  withNativeRun ? true,
  # More libraries for them: `pkgs: with pkgs; [ ... ]`.
  extraLibraries ? pkgs: [ ],
  # More programs on the app's PATH (gamescope, mangohud, gamemode...).
  extraPackages ? [ ],
  # Fast unoptimised build for pull-request CI (still runs installCheckPhase).
  fastBuild ? false,
}:

let
  # Loaded at run time (dlopen), so the linker cannot see them. They go in
  # heronite-rs's RUNPATH and never in LD_LIBRARY_PATH, which every game the
  # app starts would inherit.
  runtimeLibs = [
    vulkan-loader
    wayland
    fontconfig.lib
  ];

  runtimeTools = [
    bubblewrap
    xdg-utils
    vulkan-tools
    p7zip
    cabextract
    unzip
    gnutar
    curl
  ]
  ++ lib.optionals withStoreTools [
    umu-launcher
    legendary-gl
    gogdl
    nile
    fuse-overlayfs
    rclone
    innoextract
    winetricks
    ludusavi
  ]
  ++ extraPackages;

  # The environment nixpkgs runs umu and Heroic in (free: no Steam in it), for
  # one program at a time. On NixOS the app starts prebuilt programs with it:
  # native games, emulators, and a Wine or Proton without umu
  # (crates/launch/src/nixos.rs).
  nativeRun = steam.buildRuntimeEnv {
    pname = "heronite-native-run";
    version = "1";
    runScript = writeShellScript "heronite-native-run" ''
      # An AppImage cannot mount itself here (bubblewrap keeps setuid programs,
      # as fusermount, from their rights).
      export APPIMAGE_EXTRACT_AND_RUN=1
      exec "$@"
    '';
    # Proton is a Python script. The 64-bit Xbox client links WebKitGTK
    # even when it only downloads a game.
    extraPkgs = pkgs: [
      pkgs.python3
      pkgs.webkitgtk_4_1
      pkgs.gtk3
      pkgs.libsoup_3
    ];
    # What games link to and do not bring, beyond OpenGL and Vulkan. Not SDL2
    # and OpenAL, which most bring: they would add 700 MiB to the closure.
    # `inherit (pkgs)`, not `with pkgs`: these are 32-bit packages too, and
    # `with` would give this file's own arguments (curl...) instead.
    extraLibraries =
      pkgs:
      lib.attrValues {
        inherit (pkgs)
          alsa-lib
          curl
          dbus
          fontconfig
          freetype
          glib
          gnutls
          libGLU
          libice
          libjpeg
          libogg
          libpng
          libpulseaudio
          libsm
          libusb1
          libvorbis
          libx11
          libxcb
          libxcomposite
          libxcursor
          libxdamage
          libxext
          libxfixes
          libxi
          libxinerama
          libxkbcommon
          libxrandr
          libxrender
          libxscrnsaver
          libxt
          libxtst
          libxxf86vm
          ncurses
          nspr
          nss
          openssl
          wayland
          zlib
          ;
      }
      ++ extraLibraries pkgs;
    privateTmp = false;
    # The game outlives the thread that starts it, and the app.
    dieWithParent = false;
    meta = {
      description = "Runs a program built for the usual Linux distributions";
      mainProgram = "heronite-native-run";
    };
  };

  # Suffix: the system's own copies come first.
  wrapperArgs = [
    "--suffix"
    "PATH"
    ":"
    (lib.makeBinPath runtimeTools)
  ]
  ++ lib.optionals withStoreTools [
    "--set-default"
    "HERONITE_COMET_BIN"
    (lib.getExe comet-gog)
    "--set-default"
    "HERONITE_BUTLER"
    (lib.getExe butler)
  ]
  ++ lib.optionals withNativeRun [
    "--set-default"
    "HERONITE_NATIVE_RUN"
    (lib.getExe nativeRun)
  ];

  # Named `[profile.release.package.*]` entries in Cargo.toml are not reset by
  # `CARGO_PROFILE_RELEASE_*` environment variables, so `fastBuild` overrides
  # them explicitly via `--config`.
  releasePackageOverrides = builtins.attrNames (
    (builtins.fromTOML (builtins.readFile ../../Cargo.toml)).profile.release.package or { }
  );

  # How Cargo compiles, for the app and for dependencies.nix.
  buildArgs = {
    # Cargo.toml's thin LTO, with 16 codegen units for the dependencies too:
    # what this package was measured with.
    env =
      if fastBuild then
        {
          CARGO_PROFILE_RELEASE_OPT_LEVEL = "0";
          CARGO_PROFILE_RELEASE_LTO = "false";
          CARGO_PROFILE_RELEASE_CODEGEN_UNITS = "256";
          CARGO_PROFILE_RELEASE_STRIP = "false";
        }
      else
        {
          CARGO_PROFILE_RELEASE_LTO = "thin";
          CARGO_PROFILE_RELEASE_CODEGEN_UNITS = "16";
        };

    # Rust's own build of the compiler links with its lld, which has the same
    # problem as the one of .cargo/config.toml (see postPatch).
    RUSTFLAGS = "-Clinker-features=-lld";

    cargoBuildFlags = [
      "-p"
      "heronite"
      "-p"
      "heronite-ext-host"
    ]
    ++ lib.optionals withEpicLogin [
      "-p"
      "heronite-epic-login"
    ]
    ++ lib.optionals fastBuild (
      [
        "--config"
        "profile.release.package.heronite.codegen-units=256"
        "--config"
        "profile.release.package.heronite.strip=false"
      ]
      ++ lib.concatMap (pkg: [
        "--config"
        "profile.release.package.${pkg}.opt-level=0"
      ]) releasePackageOverrides
    );

    nativeBuildInputs = [
      pkg-config
      rustPlatform.bindgenHook
      makeBinaryWrapper
    ]
    ++ lib.optionals withEpicLogin [
      wrapGAppsHook3
    ];

    buildInputs = [
      udev
      libxcb
      libx11
      libxkbcommon
      wayland
      fontconfig
      freetype
      # nixpkgs links rusqlite to the system SQLite (LIBSQLITE3_SYS_USE_PKG_CONFIG).
      sqlite
      vulkan-loader
    ]
    ++ lib.optionals withEpicLogin [
      gtk3
      webkitgtk_4_1
      libsoup_3
      # TLS for WebKitGTK (GIO_EXTRA_MODULES, set by wrapGAppsHook3).
      glib-networking
    ];
  };

  dependencies = import ./dependencies.nix {
    inherit
      lib
      rustPlatform
      zstd
      buildArgs
      ;
  };
in
rustPlatform.buildRustPackage {
  pname = "heronite";
  version = (lib.importTOML ../../Cargo.toml).workspace.package.version;

  # Only what the build reads: no target/, dist/, screenshots or docs, and no
  # Nix files, so editing them does not rebuild the app.
  src = lib.fileset.toSource {
    root = ../..;
    fileset = lib.fileset.unions [
      ../../Cargo.toml
      ../../Cargo.lock
      ../../app
      ../../crates
      ../../vendor
      ../../data
      ../../packaging/linux/app.heronite.Heronite.desktop
      ../../packaging/linux/app.heronite.Heronite.png
      ../../packaging/linux/app.heronite.Heronite.metainfo.xml
      ../../LICENSE
      ../../THIRD-PARTY-NOTICES.md
      ../../licenses
    ];
  };

  inherit (buildArgs)
    env
    RUSTFLAGS
    cargoBuildFlags
    nativeBuildInputs
    buildInputs
    ;

  # Every dependency comes from crates.io (no git sources).
  cargoLock.lockFile = ../../Cargo.lock;

  # .cargo/config.toml passes `-fuse-ld=lld`, which bypasses Nix's ld-wrapper
  # and drops the buildInputs RUNPATHs (also covers fetchFromGitHub in nixpkgs).
  postPatch = ''
    rm -f .cargo/config.toml
    substituteInPlace crates/launch/src/gpu/detect.rs \
      --replace-fail /usr/share/hwdata/pci.ids ${hwdata}/share/hwdata/pci.ids
  '';

  # The GTK environment is for the login window only: heronite-rs passes its
  # environment to every game, and heronite-ext-host runs with an empty one.
  dontWrapGApps = true;

  # Cargo compares modification times: everything it finds built must be of the
  # same moment, after the sources of the crates.
  preBuild = ''
    tar --use-compress-program=${lib.getExe zstd} -xf ${dependencies}/target.tar.zst
    find target -exec touch -h -d "@$(date +%s)" {} +
  '';

  # The unit tests run in CI (.github/workflows/ci.yml) and some need a
  # display, the network or bubblewrap.
  doCheck = false;

  postInstall = ''
    install -Dm0644 packaging/linux/app.heronite.Heronite.desktop \
      -t "$out/share/applications"
    install -Dm0644 packaging/linux/app.heronite.Heronite.png \
      "$out/share/icons/hicolor/256x256/apps/app.heronite.Heronite.png"
    install -Dm0644 packaging/linux/app.heronite.Heronite.metainfo.xml \
      -t "$out/share/metainfo"
    install -Dm0644 LICENSE THIRD-PARTY-NOTICES.md -t "$out/share/doc/heronite"
    cp -r licenses "$out/share/doc/heronite/licenses"

    # Tells the app that Nix manages it (Package::MARKER in crates/update): it
    # says a new version is out but never replaces its own files.
    install -dm0755 "$out/share/heronite"
    echo nix > "$out/share/heronite/package-format"
  '';

  # After fixupPhase's strip and RUNPATH shrinking, which would drop these.
  postFixup = ''
    patchelf --add-rpath "${lib.makeLibraryPath runtimeLibs}" "$out/bin/heronite-rs"
    wrapProgram "$out/bin/heronite-rs" ${lib.escapeShellArgs wrapperArgs}
  ''
  + lib.optionalString withEpicLogin ''
    wrapProgram "$out/bin/heronite-epic-login" "''${gappsWrapperArgs[@]}"
  '';
  # heronite-ext-host is not wrapped: the app starts it with an empty
  # environment, in the sandbox.

  doInstallCheck = true;
  nativeInstallCheckInputs = [
    desktop-file-utils
    appstream-glib
  ];
  installCheckPhase = ''
    runHook preInstallCheck

    # --help still creates the data folder.
    export HOME="$(mktemp -d)"
    "$out/bin/heronite-rs" --help > help.txt
    head -1 help.txt
    # Ends with code 0 at the end of stdin.
    "$out/bin/heronite-ext-host" < /dev/null
    ${lib.optionalString withEpicLogin ''
      if ldd "$out/bin/.heronite-epic-login-wrapped" | grep -q "not found"; then
        ldd "$out/bin/.heronite-epic-login-wrapped"
        exit 1
      fi
    ''}
    [ "$(cat "$out/share/heronite/package-format")" = "nix" ]
    desktop-file-validate "$out/share/applications/app.heronite.Heronite.desktop"
    appstream-util validate-relax --nonet "$out/share/metainfo/app.heronite.Heronite.metainfo.xml"

    runHook postInstallCheck
  '';

  passthru = { inherit dependencies; };

  meta = {
    description = "Fast native game launcher for Steam, Epic, GOG, emulators and more";
    longDescription = ''
      Every game you own in one Collection: Steam, Epic Games, GOG, Amazon
      Games, Battle.net, EA app, Ubisoft Connect, Rockstar Games, emulated
      ROMs, and native Linux and Windows games, launched natively, with Wine
      or Proton, or through an emulator. Records every session, with play
      time statistics and a controller-first console mode.
    '';
    homepage = "https://heronite.app";
    changelog = "https://github.com/RafaelGoulartB/Heronite/releases";
    license = lib.licenses.gpl3Only;
    mainProgram = "heronite-rs";
    platforms = [ "x86_64-linux" ];
  };
}
