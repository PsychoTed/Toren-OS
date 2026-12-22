### Tests: the Settings check waits for the focus (GUI-175)

- `apps/check-settings.py` waits until the app has shown where a Tab led before it presses the next
  one. On a slow machine it pressed one too many, and Enter then landed on another button.
