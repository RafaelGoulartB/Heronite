# The crates of Cargo.lock (and vendor/), compiled without the app: package.nix
# starts from them, so a change to the app compiles only the app. They are built
# again when a Cargo.toml, Cargo.lock, vendor/ or nixpkgs changes.
{
  lib,
  rustPlatform,
  zstd,
  # What decides how Cargo compiles them, the same as the app's.
  buildArgs,
}:

let
  root = ../..;
  inherit ((lib.importTOML (root + "/Cargo.toml")).workspace.package) version;

  # A release changes the app's version and nothing here.
  withoutVersion = lib.replaceStrings [ ''version = "${version}"'' ] [ ''version = "0.0.0"'' ];
  lockFile = lib.concatMapStringsSep "\n\n" (
    package:
    if lib.hasInfix "name = \"heronite" package && !lib.hasInfix "\nsource = " package then
      withoutVersion package
    else
      package
  ) (lib.splitString "\n\n" (builtins.readFile (root + "/Cargo.lock")));

  crates = [
    "app"
  ]
  ++ map (name: "crates/${name}") (
    lib.attrNames (lib.filterAttrs (_: type: type == "directory") (builtins.readDir (root + "/crates")))
  );

  # Empty programs in the place of the app's code: the files Cargo looks for to
  # know what each crate has.
  standIns = lib.concatMap (
    crate:
    let
      manifest = lib.importTOML (root + "/${crate}/Cargo.toml");
      inDirectory = directory: map (target: target.path or "${directory}/${target.name}.rs");
      files =
        lib.filter (file: lib.pathExists (root + "/${crate}/${file}")) [
          "build.rs"
          "src/lib.rs"
          "src/main.rs"
        ]
        ++ lib.catAttrs "path" ((manifest.bin or [ ]) ++ [ (manifest.lib or { }) ])
        ++ inDirectory "tests" (manifest.test or [ ])
        ++ inDirectory "benches" (manifest.bench or [ ])
        ++ inDirectory "examples" (manifest.example or [ ]);
    in
    map (file: "${crate}/${file}") (lib.unique files)
  ) crates;
in
rustPlatform.buildRustPackage (
  buildArgs
  // {
    pname = "heronite-dependencies";
    version = "0";

    src = lib.fileset.toSource {
      inherit root;
      fileset = lib.fileset.unions (
        [ (root + "/vendor") ] ++ map (crate: root + "/${crate}/Cargo.toml") crates
      );
    };

    cargoLock.lockFileContents = lockFile;

    cargoToml = withoutVersion (builtins.readFile (root + "/Cargo.toml"));
    inherit lockFile standIns;
    passAsFile = [
      "cargoToml"
      "lockFile"
    ];
    postUnpack = ''
      cp "$cargoTomlPath" "$sourceRoot/Cargo.toml"
      cp "$lockFilePath" "$sourceRoot/Cargo.lock"
      for file in $standIns; do
        mkdir -p "$sourceRoot/''${file%/*}"
        echo 'pub fn main() {}' > "$sourceRoot/$file"
      done
    '';

    nativeBuildInputs = buildArgs.nativeBuildInputs ++ [ zstd ];

    doCheck = false;
    dontFixup = true;

    # Without what the stand-ins left, so that Cargo always compiles the app.
    installPhase = ''
      runHook preInstall
      find target -name '*heronite*' -prune -exec rm -rf {} +
      mkdir "$out"
      tar --sort=name --mtime=@1 --owner=0 --group=0 --numeric-owner -cf - target \
        | zstd -T"$NIX_BUILD_CORES" -6 -o "$out/target.tar.zst"
      runHook postInstall
    '';
  }
)
