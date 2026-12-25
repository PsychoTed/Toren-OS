### File service: snapshots of changes to the system

- `tfs-server` can save the user's own changes to the system, list the ten latest snapshots, go back to one and remove one (ADR-0064). They lie in a volume of their own, `system-local`, which is made with the first snapshot; the user's files never go back with them. Only the powerbox can ask, and nothing asks yet: the unlock comes in a later step.
