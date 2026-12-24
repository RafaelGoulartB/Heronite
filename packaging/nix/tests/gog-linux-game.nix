# Heronite on NixOS installs a native Linux game from GOG and starts it (see
# "Testing it" in ../README.md). A virtual machine without internet, where
# fake-gog.py answers for GOG; gogdl, the app and the system are the real ones.
{ module, package }:

{ pkgs, lib, ... }:

let
  gog = [
    "api.gog.com"
    "auth.gog.com"
    "content-system.gog.com"
    "embed.gog.com"
    "gog-cdn-fastly.gog.com"
  ];

  cert = pkgs.runCommand "fake-gog-cert" { nativeBuildInputs = [ pkgs.openssl ]; } ''
    mkdir $out
    openssl req -x509 -newkey rsa:2048 -nodes -days 36500 -subj "/CN=Fake GOG" \
      -addext "subjectAltName=${lib.concatMapStringsSep "," (h: "DNS:${h}") gog}" \
      -keyout $out/key.pem -out $out/cert.pem
  '';

  # As GOG ships them: a start.sh for /bin/bash, and a program built for the
  # usual distributions (their loader, the system's X11, OpenGL and ALSA).
  game =
    pkgs.runCommandCC "native-game"
      {
        nativeBuildInputs = [ pkgs.patchelf ];
        buildInputs = with pkgs; [
          libx11
          libGL
          alsa-lib
        ];
      }
      ''
        mkdir -p $out/game
        cat > game.c <<'C'
        #include <stdio.h>
        #include <stdlib.h>
        int main(void) {
          char path[4096];
          snprintf(path, sizeof path, "%s/native-game-ran", getenv("HOME"));
          FILE *f = fopen(path, "w");
          if (!f) return 1;
          fputs("ok\n", f);
          return fclose(f);
        }
        C
        $CC game.c -o $out/game/native-game -Wl,--no-as-needed -lX11 -lGL -lasound
        patchelf --set-interpreter /lib64/ld-linux-x86-64.so.2 --remove-rpath $out/game/native-game
        cat > $out/start.sh <<'SH'
        #!/bin/bash
        cd "$(dirname "''${BASH_SOURCE[0]}")/game" && ./native-game
        SH
        chmod +x $out/start.sh
      '';
in
{
  name = "heronite-gog-linux-game";

  nodes.machine = {
    imports = [ module ];
    programs.heronite = {
      enable = true;
      inherit package;
      extraPackages = [ pkgs.hello ];
    };
    users.users.alice = {
      isNormalUser = true;
      uid = 1000;
    };
    environment.systemPackages = [ pkgs.python3 ];

    networking.hosts."127.0.0.1" = gog;
    # The app looks for the internet at this address before it downloads.
    networking.interfaces.lo.ipv4.addresses = [
      {
        address = "1.1.1.1";
        prefixLength = 32;
      }
    ];
    systemd.services.fake-gog = {
      wantedBy = [ "multi-user.target" ];
      serviceConfig.ExecStart = "${lib.getExe pkgs.python3} ${./fake-gog.py} ${game} ${cert}/cert.pem ${cert}/key.pem";
    };
    virtualisation.memorySize = 1536;
  };

  testScript = ''
    import json

    # No display (the test driver names one): the app runs without a window.
    ENV = "env -u DISPLAY XDG_RUNTIME_DIR=/run/user/1000 REQUESTS_CA_BUNDLE=${cert}/cert.pem"
    DATA = "/home/alice/.local/share/heronite"

    def alice(command):
        return f"su - alice -c '{ENV} {command}'"

    machine.wait_for_unit("multi-user.target")
    machine.wait_for_open_port(443)
    machine.succeed("loginctl enable-linger alice")
    machine.wait_for_file("/run/user/1000")

    with subtest("installs a native Linux game from GOG"):
        machine.succeed(alice(f"python3 ${./gog-library.py} {DATA} /home/alice/Games"))
        machine.succeed(alice("heronite-rs --no-gui > app.log 2>&1 &"))
        ended, _ = machine.execute("timeout 90 sh -c 'until grep -q \"Native Game: installation\" /home/alice/app.log; do sleep 1; done'", timeout=None)
        print(machine.succeed("cat /home/alice/app.log"))
        assert ended == 0, "the install did not end"
        done = json.loads(machine.succeed(f"cat {DATA}/store/download-manager.json"))["finished"][0]
        assert done["status"] == "done", done.get("error")
        machine.succeed("test -x \"/home/alice/Games/Native Game/start.sh\"")
        # The module's extraPackages reach the app, which is the package's own.
        app = machine.succeed("pgrep -f '^heronite-rs --no-gui'").strip()
        machine.succeed(f"grep -qF ${pkgs.hello}/bin /proc/{app}/environ")
        exe = machine.succeed(f"readlink /proc/{app}/exe").strip()
        assert exe == "${package}/bin/.heronite-rs-wrapped", exe
        machine.succeed("pkill -f [h]eronite-rs")
        machine.wait_until_fails("pgrep -f [h]eronite-rs", timeout=30)

    with subtest("starts it"):
        machine.execute(alice("timeout 60 heronite-rs --launch gog 1000000001 --no-gui > launch.log 2>&1"))
        print(machine.succeed("cat /home/alice/launch.log"))
        machine.succeed("test -s /home/alice/native-game-ran")
  '';
}
