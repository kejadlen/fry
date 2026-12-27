{
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs = { self, nixpkgs, ... }:
    let
      forAllSystems = nixpkgs.lib.genAttrs [ "aarch64-darwin" "aarch64-linux" "x86_64-linux" ];
    in
    {
      devShells = forAllSystems (system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
        in
        {
          default = pkgs.mkShell {
            packages = [
              pkgs.cargo
              pkgs.rustc
              pkgs.clippy
              pkgs.rustfmt
              pkgs.rust-analyzer
              # bin/coverage and `just mutants`.
              pkgs.grcov
              pkgs.jq
              pkgs.bc
              pkgs.just
              pkgs.cargo-mutants
              # hegeltest runs its engine through uv.
              pkgs.uv
              # Audits the workflows in CI.
              pkgs.zizmor
            ];

            # There is no rustup llvm-tools component here, so bin/coverage
            # points grcov at the LLVM that rustc was built with.
            LLVM_PATH = "${pkgs.rustc.llvmPackages.llvm}/bin";

            RUST_SRC_PATH = "${pkgs.rustPlatform.rustLibSrc}";
          };
        });
    };
}
