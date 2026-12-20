### Apps menu tests work with any number of apps (GUI-105)

- The compositor's Apps menu tests no longer assume the generated menu fits above a button at
  y = 200 or on a 480 px screen. Positions, the panel height and the terminal's row are derived from
  the generated tree, so registering an app (such as Halo Deal) cannot break them. The menu code was
  right: an eight-row menu correctly opens below a button that has no room above it.
- The floating-button test is stricter: it also checks the exact boundary where the menu just fits
  above the trusted margin and one pixel lower, where it must open below.
- App IDs with digits (allowed by the manifest rule) no longer fail the menu-tree ID test.
- New `tools/check-menu-growth.py`, run in the `user` CI job, runs the compositor tests with 1, 5
  and 60 throwaway app manifests in mixed categories.
