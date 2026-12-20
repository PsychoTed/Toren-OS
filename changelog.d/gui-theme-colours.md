### GUI: theme colours and trusted controls (GUI-127 through GUI-132)

- Title strips use the raised surface and text roles. The pointer stays visible on light panels and missing menu entries meet AA on Night without changing the console palette.
- Trusted window buttons and close prompt padding keep fixed colours. The toolkit shares Night with the settings service and CI checks for embedded colours.
- GUI-134 and GUI-135: trusted windows keep a fixed fill while awaiting a frame and at scaling seams. An opaque outline keeps the pointer and resize shapes visible on both dark and light content.
