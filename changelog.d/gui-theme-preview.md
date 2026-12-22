### Try a theme for 15 seconds

- `theme try <name>` shows a bundled or saved theme without saving it. The desktop asks **Keep this
  look?** above every window, in system colours, and counts down (ADR-0043). Click **Keep** or press
  Super+K to save it. **Go back**, or no answer within 15 seconds, returns the saved look.
- The settings service holds the timer and the preview only in memory, so a crash or a restart also
  brings the saved look back.
- The theme importer's right now also covers listing saved themes and starting a preview, never keeping one.
