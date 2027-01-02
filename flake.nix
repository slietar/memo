{
  inputs = {
    nixpkgs.url = "github:nixos/nixpkgs/release-26.11";
    crane.url = "github:ipetkov/crane";
    flake-parts.url = "github:hercules-ci/flake-parts";
  };

  outputs = inputs: inputs.flake-parts.lib.mkFlake { inherit inputs; } {
    systems = [ "aarch64-linux" "x86_64-linux" "aarch64-darwin" ];
    perSystem = { pkgs, lib, self', ... }:
      let
        craneLib = inputs.crane.mkLib pkgs;

        commonArgs = {
          pname = "memo-server";
          # Keep migrations/*.sql, which sqlx::migrate! embeds.
          src = lib.cleanSourceWith {
            src = ./backend;
            filter = path: type:
              lib.hasInfix "/migrations" path || craneLib.filterCargoSources path type;
          };
          strictDeps = true;
        };

        cargoArtifacts = craneLib.buildDepsOnly (commonArgs // {
          # Nothing runs clippy or check on these artifacts, so don't compile
          # every dependency (and its build scripts) a second time for it.
          cargoCheckCommand = "true";
        });
      in {
      packages.default = self'.packages.server;

      packages.server = craneLib.buildPackage (commonArgs // {
        inherit cargoArtifacts;
        # reqwest clients can't be created without CA certificates, which the
        # sandbox has none of.
        SSL_CERT_FILE = "${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt";
        meta.mainProgram = "memo-server";
      });

      # The PWA, served by the server with `staticDir`.
      packages.web = pkgs.buildNpmPackage {
        name = "memo-web";
        src = ./frontend;
        npmDeps = pkgs.importNpmLock { npmRoot = ./frontend; };
        npmConfigHook = pkgs.importNpmLock.npmConfigHook;

        installPhase = ''
          runHook preInstall
          cp -rT dist $out
          runHook postInstall
        '';
      };

      devShells.default = pkgs.mkShell {
        inputsFrom = [ self'.packages.server self'.packages.web ];
        nativeBuildInputs = [
          pkgs.cargo
          pkgs.rustfmt
        ];
      };
    };

    flake.nixosModules.default = { config, lib, pkgs, utils, ... }:
      let
        cfg = config.services.memo;
        packages = inputs.self.packages.${pkgs.stdenv.hostPlatform.system};
        configFormat = pkgs.formats.toml { };
      in {
        options.services.memo = {
          enable = lib.mkEnableOption "Memo, spaced repetition over Markdown in Git";

          package = lib.mkOption {
            type = lib.types.package;
            default = packages.server;
            defaultText = lib.literalExpression "memo.packages.\${system}.server";
            description = "The memo-server package.";
          };

          config = lib.mkOption {
            type = configFormat.type;
            default = { };
            example = lib.literalExpression ''
              {
                vapidSubject = "https://memo.example.com";
                github.clientId = "Iv23...";
                github.clientSecret.file = "/run/credentials/memo.service/github-client-secret";
                github.appSlug = "my-memo";
                users.simon.githubUsername = "slietar";
              }
            '';
            description = ''
              Configuration, written to a TOML file in the world-readable Nix store.
              Read secrets from files instead (`github.clientSecret.file = "...";`
              rather than `github.clientSecret.value = "...";`).
              `users` lists everyone who can sign in.
            '';
          };

          hostname = lib.mkOption {
            type = lib.types.str;
            default = "127.0.0.1";
            description = "Address to listen on.";
          };

          port = lib.mkOption {
            type = lib.types.port;
            default = 3000;
            description = "Port to listen on.";
          };
        };

        config = lib.mkIf cfg.enable {
          services.memo.config = {
            dataDir = "/var/lib/memo";
            listen =
              if lib.hasInfix ":" cfg.hostname
              then "[${cfg.hostname}]:${toString cfg.port}"
              else "${cfg.hostname}:${toString cfg.port}";
            staticDir = lib.mkDefault packages.web;
          };

          systemd.services.memo = {
            description = "Memo";
            wantedBy = [ "multi-user.target" ];
            wants = [ "network-online.target" ];
            after = [ "network-online.target" ];

            serviceConfig = {
              ExecStart = utils.escapeSystemdExecArgs [
                (lib.getExe cfg.package)
                "--config" (configFormat.generate "memo.toml" cfg.config)
              ];
              DynamicUser = true;
              StateDirectory = "memo";
              StateDirectoryMode = "0700";
              Restart = "on-failure";
            };
          };
        };
      };
  };
}
