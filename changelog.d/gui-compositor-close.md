### Compositor close requests

- Add a trusted close confirmation prompt and SurfaceClosed delivery for the
  native GUI compositor. Keep a close serial outstanding when the user
  chooses Wait.
- Ignore stale configure acknowledgments and require canonical empty damage.
