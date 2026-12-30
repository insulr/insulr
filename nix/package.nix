{
  lib,
  stdenv,
  rustPlatform,
  cargo,
  rustc,
  gettext,
  pkg-config,
  makeShellWrapper,
  wrapGAppsHook4,
  adwaita-icon-theme,
  glib-networking,
  gst_all_1,
  gtk4,
  libadwaita,
  libxkbcommon,
  oniguruma,
  vte-gtk4,
  wayland,
  webkitgtk_6_0,
  bash,
  fish,
  git,
  shared-mime-info,
  writableTmpDirAsHomeHook,
  zsh,
  # For a package of a release: without it `insulr --version` says that this
  # is a development build.
  release ? false,
}:

let
  saveWrapped = ''
    for insulr_name in $INSULR_WRAPPED; do
      unset "INSULR_UNWRAPPED_$insulr_name"
      if [ -n "''${!insulr_name+set}" ]; then
        export "INSULR_UNWRAPPED_$insulr_name=''${!insulr_name}"
      fi
    done
  '';
in
stdenv.mkDerivation {
  pname = "insulr";
  version = (lib.importTOML ../Cargo.toml).workspace.package.version;

  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../Cargo.lock
      ../Cargo.toml
      ../LICENSE-APACHE
      ../LICENSE-MIT
      ../Makefile
      ../THIRD-PARTY-NOTICES
      ../crates
      ../data
      ../po
      ../scripts/check-fixtures.sh
      ../skills
    ];
  };

  cargoDeps = rustPlatform.importCargoLock { lockFile = ../Cargo.lock; };

  nativeBuildInputs = [
    cargo
    rustc
    rustPlatform.cargoSetupHook
    gettext
    pkg-config
    makeShellWrapper
    wrapGAppsHook4
  ];

  buildInputs = [
    glib-networking
    gst_all_1.gst-libav
    gst_all_1.gst-plugins-base
    gst_all_1.gst-plugins-good
    gtk4
    libadwaita
    libxkbcommon
    oniguruma
    vte-gtk4
    wayland
    webkitgtk_6_0
  ];

  # The tests take as long again as the build, so only the flake's check
  # has them on.
  doCheck = false;
  nativeCheckInputs = [
    bash
    fish
    git
    shared-mime-info.out
    writableTmpDirAsHomeHook
    zsh
  ];

  makeFlags = [
    "PREFIX=$(out)"
    "CARGO_TARGET_DIR=target"
    "CARGOFLAGS=--frozen"
  ]
  ++ lib.optional release "INSULR_RELEASE=1";

  # Shell integration loads VTE's vte.sh, which NixOS has in no fixed place.
  env.INSULR_PROFILE_D = "${vte-gtk4}/etc/profile.d";

  preBuild = ''
    export CARGO_BUILD_JOBS=$NIX_BUILD_CORES RUST_TEST_THREADS=$NIX_BUILD_CORES
  '';

  # Stripped, a crash report has no function names.
  dontStrip = true;

  # Only insulr-app loads GTK, so it alone gets the variables that say where
  # GTK, GStreamer and GIO find their modules. The terminals and programs it
  # starts get what those held before (see crates/insulr-core/src/wrapped.rs).
  dontWrapGApps = true;
  postFixup = ''
    names=$(printf '%s\n' "''${gappsWrapperArgs[@]}" | sed -nE '/^--(set|set-default|prefix|suffix)$/ { n; p }' | sort -u | xargs)
    wrapProgramShell $out/bin/insulr-app \
      --run "export INSULR_WRAPPED='$names'" \
      --run ${lib.escapeShellArg saveWrapped} \
      "''${gappsWrapperArgs[@]}" \
      --suffix XDG_DATA_DIRS : ${
        lib.makeSearchPath "share" [
          adwaita-icon-theme
          shared-mime-info
        ]
      }
  '';

  meta = {
    description = "Terminals, browsers, and apps, side by side";
    homepage = "https://insulr.dev";
    license = with lib.licenses; [
      mit
      asl20
    ];
    platforms = [
      "x86_64-linux"
      "aarch64-linux"
    ];
    mainProgram = "insulr";
  };
}
