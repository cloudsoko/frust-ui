# Frust UI

`frust-ui` is Frust's portable, Topcoat-native design-system crate. It exports:

- `DESIGN_CSS`, containing the light and dark `--fui-*` token layers plus reusable component and gallery rules;
- `DESIGN_TOKENS`, the public token vocabulary applications can validate against;
- `components`, the server-rendered `fui_*` component set; and
- the standalone `/ui-gallery` proof route, registered through Topcoat discovery.

Application chrome is intentionally outside this crate. Consumers serve `DESIGN_CSS` before their own chrome stylesheet and may re-export `components::*` to preserve local call-site paths.
