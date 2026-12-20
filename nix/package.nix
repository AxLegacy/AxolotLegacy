# SPDX-FileCopyrightText: 2026 Axolotl Team
# SPDX-License-Identifier: GPL-3.0-only

{
  inputs,
  callPackage,
  lib,
  runCommand,
  symlinkJoin,

  launchEnv ? { },
  ...
}:
let
  enwrap = callPackage ./enwrap.nix { inherit inputs launchEnv; };
  desktop = callPackage ./desktop.nix { inherit inputs; };
  fileTypes = runCommand "axlegacy-file-types" { } ''
    install -Dm644 ${../apps/app/linux/file-types.xml} "$out/share/mime/packages/io.github.axlegacy.launcher.xml"
    install -Dm644 ${../packages/assets/file-icons/mrpack.svg} "$out/share/icons/hicolor/scalable/mimetypes/io.github.axlegacy.launcher-mrpack.svg"
    install -Dm644 ${../packages/assets/file-icons/schem.svg} "$out/share/icons/hicolor/scalable/mimetypes/application-x-axlegacy-schematic.svg"
  '';
in
symlinkJoin {
  name = "axolotl-legacy";
  paths = [
    enwrap
    desktop
    fileTypes
  ];
  meta = {
    description = "Axolotl Legacy: Your last launcher.";
    longDescription = ''
      Axolotl Legacy is a free, open-source, ad-free, cross-platform Minecraft Java Edition launcher for searching, installing, and updating mods, modpacks, resource packs, and shaders from Modrinth and CurseForge, with Axolotl Labs built in.
    '';
    homepage = "https://github.com/AxLegacy/AxolotLegacy";
    license = lib.licenses.gpl3Only;
    platforms = [
      "x86_64-linux"
      "aarch64-linux"
    ];
    mainProgram = "axolotl-legacy";
  };
}
