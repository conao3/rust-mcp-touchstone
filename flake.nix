{
  description = "Strict MCP conformance verifier, checking proxy, and cross-LLM tool JSON Schema validator";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-parts.url = "github:hercules-ci/flake-parts";
    treefmt-nix = {
      url = "github:numtide/treefmt-nix";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = inputs @ {flake-parts, ...}:
    flake-parts.lib.mkFlake {inherit inputs;} {
      systems = ["x86_64-linux" "aarch64-linux" "aarch64-darwin"];

      imports = [
        inputs.treefmt-nix.flakeModule
      ];

      perSystem = {
        config,
        pkgs,
        ...
      }: let
        cargoToml = builtins.fromTOML (builtins.readFile ./Cargo.toml);
        src = pkgs.lib.fileset.toSource {
          root = ./.;
          fileset = pkgs.lib.fileset.unions [
            ./Cargo.toml
            ./Cargo.lock
            ./src
            ./tests
          ];
        };
      in {
        packages = {
          default = pkgs.rustPlatform.buildRustPackage {
            pname = cargoToml.package.name;
            inherit (cargoToml.package) version;
            inherit src;
            cargoLock = {
              lockFile = ./Cargo.lock;
            };
            nativeBuildInputs = [pkgs.cmake];
            dontCargoUseSystemLibs = true;
            nativeCheckInputs = [pkgs.cacert];
            preCheck = ''
              export SSL_CERT_FILE="${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt"
            '';
            meta = {
              inherit (cargoToml.package) description;
              homepage = cargoToml.package.repository;
              license = pkgs.lib.licenses.asl20;
              mainProgram = "mcp-touchstone";
              platforms = pkgs.lib.platforms.unix;
            };
          };
        };

        apps.default = {
          type = "app";
          program = pkgs.lib.getExe config.packages.default;
          meta.description = cargoToml.package.description;
        };

        devShells.default = pkgs.mkShell {
          packages = with pkgs; [
            rustc
            cargo
            rust-analyzer
            clippy
            rustfmt
            gnumake
          ];
        };

        treefmt = {
          projectRootFile = "flake.nix";
          programs = {
            rustfmt.enable = true;
            alejandra.enable = true;
          };
        };
      };
    };
}
