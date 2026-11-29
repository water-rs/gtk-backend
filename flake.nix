{
  description = "Locked Linux native dependencies for WaterUI GTK4 backend CI and development";

  inputs = {
    # Pin stable NixOS (glibc 2.42) rather than rolling nixos-unstable (glibc 2.43+):
    # glibc 2.43+ versions standard libm symbols (acosf/asinf/atan2f/cosh/sinh) that
    # rustup's host-glibc rustc cannot dlopen when loading proc-macro .so crates on Ubuntu 24.04.
    nixpkgs.url = "https://channels.nixos.org/nixos-26.05/nixexprs.tar.xz";
  };

  outputs = { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f system);
    in
    {
      packages = forAllSystems (system:
        let
          pkgs = import nixpkgs { inherit system; };
        in
        {
          runtime-fonts-conf = pkgs.makeFontsConf {
            fontDirectories = [
              pkgs.noto-fonts
              pkgs.noto-fonts-cjk-sans
              pkgs.noto-fonts-color-emoji
            ];
          };
        }
      );

      devShells = forAllSystems (system:
        let
          pkgs = import nixpkgs { inherit system; };
          inherit (pkgs) lib;

          rpathFlags = pkgsList:
            lib.concatMapStringsSep " " (p: "-rpath ${lib.getLib p}/lib") pkgsList;

          desktopLibs = [
            pkgs.alsa-lib
            pkgs.libva
            pkgs.fontconfig
            pkgs.libgbm
            pkgs.mesa
            pkgs.libglvnd
            pkgs.libepoxy
            pkgs.graphene
            pkgs.libxcb
            pkgs.libx11
            pkgs.cairo
            pkgs.glib
            pkgs.pango
            pkgs.gdk-pixbuf
            pkgs.gtk4
            pkgs.libadwaita
            pkgs.webkitgtk_6_0
            pkgs.libsoup_3
            pkgs.pipewire
            pkgs.systemdLibs
            pkgs.wayland
            pkgs.wayland-protocols
            pkgs.libxkbcommon
            pkgs.gsettings-desktop-schemas
          ];

          desktopRpathLibs = [
            pkgs.libgbm
            pkgs.mesa
            pkgs.libglvnd
            pkgs.libepoxy
            pkgs.graphene
            pkgs.wayland
            pkgs.libxkbcommon
            pkgs.libxcb
            pkgs.libx11
            pkgs.cairo
            pkgs.libva
            pkgs.alsa-lib
            pkgs.pipewire
            pkgs.systemdLibs
            pkgs.fontconfig
            pkgs.glib
            pkgs.pango
            pkgs.gdk-pixbuf
            pkgs.gtk4
            pkgs.libadwaita
            pkgs.webkitgtk_6_0
            pkgs.libsoup_3
          ];

          gpuLibs = [
            pkgs.vulkan-loader
            pkgs.vulkan-headers
            pkgs.mesa
            pkgs.libglvnd
          ];

          gpuRpathLibs = [
            pkgs.vulkan-loader
            pkgs.mesa
            pkgs.libglvnd
          ];

          dbusRunSession = pkgs.writeShellScriptBin "dbus-run-session" ''
            for arg in "$@"; do
              case "$arg" in
                --config-file|--config-file=*)
                  exec ${pkgs.dbus}/bin/dbus-run-session "$@"
                  ;;
              esac
            done
            exec ${pkgs.dbus}/bin/dbus-run-session \
              --config-file=${pkgs.dbus}/share/dbus-1/session.conf "$@"
          '';

          headlessTools = [
            dbusRunSession
            pkgs.xvfb-run
            pkgs.xorg-server
            pkgs.xauth
            pkgs.openbox
            pkgs.dbus
            pkgs.xdotool
          ];

          e2eTools = headlessTools ++ [
            pkgs.imagemagickBig
            pkgs.xwininfo
            pkgs.xprop
          ];

          fontsConf = self.packages.${system}.runtime-fonts-conf;
          mesaLib = lib.getLib pkgs.mesa;
          icdArch = if pkgs.stdenv.hostPlatform.isx86_64 then "x86_64" else "aarch64";
          lavapipeIcd = "${mesaLib}/share/vulkan/icd.d/lvp_icd.${icdArch}.json";
          eglVendorDir = "${mesaLib}/share/glvnd/egl_vendor.d";
          gtkDataDirs = lib.concatStringsSep ":" [
            "${pkgs.gtk4}/share/gsettings-schemas/${pkgs.gtk4.name}"
            "${pkgs.gsettings-desktop-schemas}/share/gsettings-schemas/${pkgs.gsettings-desktop-schemas.name}"
          ];
        in
        {
          default = pkgs.mkShell {
            nativeBuildInputs = [
              pkgs.pkg-config
              pkgs.nasm
              pkgs.spirv-tools
            ] ++ e2eTools;
            buildInputs = desktopLibs ++ gpuLibs;
            FONTCONFIG_FILE = "${fontsConf}";
            VK_DRIVER_FILES = lavapipeIcd;
            VK_ICD_FILENAMES = lavapipeIcd;
            __EGL_VENDOR_LIBRARY_DIRS = eglVendorDir;
            LIBGL_DRIVERS_PATH = "${mesaLib}/lib/dri";
            GTK_NIX_XDG_DATA_DIRS = gtkDataDirs;
            WGPU_BACKEND = "vulkan";
            GALLIUM_OVERRIDE_CPU_CAPS = "avx";
            NIX_LDFLAGS = rpathFlags (desktopRpathLibs ++ gpuRpathLibs);
          };

          desktop = pkgs.mkShell {
            nativeBuildInputs = [
              pkgs.pkg-config
              pkgs.nasm
              pkgs.spirv-tools
            ];
            buildInputs = desktopLibs;
            GTK_NIX_XDG_DATA_DIRS = gtkDataDirs;
            WATERUI_NIX_RPATH_LDFLAGS = rpathFlags desktopRpathLibs;
          };

          gpu = pkgs.mkShell {
            nativeBuildInputs = [ pkgs.pkg-config ];
            buildInputs = gpuLibs;
            WATERUI_NIX_MESA_LIB = "${mesaLib}";
            WATERUI_NIX_RPATH_LDFLAGS = rpathFlags gpuRpathLibs;
            WGPU_BACKEND = "vulkan";
            GALLIUM_OVERRIDE_CPU_CAPS = "avx";
          };

          extra-headless = pkgs.mkShellNoCC {
            packages = headlessTools;
          };

          extra-e2e = pkgs.mkShellNoCC {
            packages = e2eTools;
          };
        }
      );
    };
}
