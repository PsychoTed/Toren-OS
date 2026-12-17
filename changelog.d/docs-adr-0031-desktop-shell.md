### Docs: desktop shell design (ADR-0031, proposal)

- ADR-0031: top bar with logo start button, workspace indicator, tray (security, network, sound, battery) and clock; bottom dock; two-level start tree with IDs only.
- Window style (rounded corners via precomputed masks, 9-slice shadows, thin toolkit scrollbars, opt-in translucency) and a glass look from a wallpaper blurred once at quarter resolution; trusted surfaces never translucent.
- Workspaces as a global pool (Super+1..9, Super+Ctrl+arrows, Super+Shift+N, Super+Tab overview) and extend/clone per output set (blocked on a multi-output display driver); phased plan with QEMU tests and Surface Pro 2 cost notes.
- Glass is a user setting: `theme.glass.mode` off/wallpaper/live (guarded CPU blur)/gpu, plus tint, opacity, strength and per-surface choice.
- docs/THEMES.md: how to build your own theme (file format, colour roles, glass, automatic checks) and why trusted UI cannot be themed.
