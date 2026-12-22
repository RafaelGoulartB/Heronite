"""Heronite's data folder of a user signed in to GOG, with fake-gog.py's game waiting
in the download queue: the app installs it when it starts.

usage: gog-library.py <data folder> <games folder>
"""

import json
import os
import sys
import time

GAME_ID = "1000000001"


def main():
    data, games = sys.argv[1:3]
    game = {
        "runner": "gog",
        "app_name": GAME_ID,
        "title": "Native Game",
        "is_installed": False,
        "is_linux_native": True,
        "install": {"is_dlc": False},
        "folder_name": "Native Game",
        "canRunOffline": True,
    }
    token = {"access_token": "t", "refresh_token": "r", "expires_in": 10**9, "loginTime": time.time()}
    install = {
        "appName": GAME_ID,
        "path": games,
        "installLanguage": "en-US",
        "runner": "gog",
        "platformToInstall": "linux",
        "gameInfo": game,
    }
    files = {
        "gog_store/auth.json": {"46899977096215655": token},
        "gog_store/config.json": {"isLoggedIn": True},
        "store_cache/gog_library.json": {"games": [game], "__timestamp": {"games": "2099-01-01T00:00:00.000Z"}},
        "store/download-manager.json": {"finished": [], "queue": [{"type": "install", "params": install}]},
    }
    for name, value in files.items():
        path = os.path.join(data, name)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w") as file:
            json.dump(value, file)
    os.makedirs(games, exist_ok=True)


if __name__ == "__main__":
    main()
