# SPDX-FileCopyrightText: 2026 Axolotl Team
# SPDX-License-Identifier: GPL-3.0-only

{
  inputs,
  makeDesktopItem,
  ...
}:
makeDesktopItem {
  categories = [ "Game" ];
  desktopName = "Axolotl Legacy";
  exec = "axolotl-legacy %f";
  icon = "${../apps/app/icons/icon.png}";
  mimeTypes = [
    "application/x-modrinth-modpack+zip"
    "application/x-axlegacy-schematic"
    "x-scheme-handler/axlegacy"
  ];
  name = "Axolotl Legacy";
  startupWMClass = "Axolotl Legacy";
  terminal = false;
  type = "Application";
}
