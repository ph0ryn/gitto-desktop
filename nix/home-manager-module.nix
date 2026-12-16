self:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.programs.gitto-desktop;
  tomlFormat = pkgs.formats.toml { };
  defaultPackage = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
in
{
  options.programs.gitto-desktop = {
    enable = lib.mkEnableOption "gitto-desktop";

    package = lib.mkOption {
      type = lib.types.nullOr lib.types.package;
      default = defaultPackage;
      defaultText = lib.literalExpression "inputs.gitto-desktop.packages.\${pkgs.stdenv.hostPlatform.system}.default";
      description = ''
        The gitto-desktop package to install. Set to `null` to manage only configuration.
      '';
    };

    settings = lib.mkOption {
      type = tomlFormat.type;
      default = { };
      example = lib.literalExpression ''
        {
          appearance = {
            theme = "system";
            light_transparency = "high";
            dark_transparency = "high";
          };
          code = {
            font_size = 13.0;
            line_height = 1.5;
            wrap = false;
            colors = "follow_theme";
          };
          diff = {
            layout = "unified";
          };
        }
      '';
      description = ''
        Configuration written to `$XDG_CONFIG_HOME/gitto-desktop.toml`
        (or `~/.config/gitto-desktop.toml`).
      '';
    };
  };

  config = lib.mkIf cfg.enable {
    home.packages = lib.optional (cfg.package != null) cfg.package;

    xdg.configFile."gitto-desktop.toml" = lib.mkIf (cfg.settings != { }) {
      source = tomlFormat.generate "gitto-desktop.toml" cfg.settings;
    };
  };
}
