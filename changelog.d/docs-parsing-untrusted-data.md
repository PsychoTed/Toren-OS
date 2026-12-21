### Docs: rules for parsing untrusted data

- `SECURITY_MODEL.md` states three design rules for parsers of foreign data: only listed formats, a
  separate process with minimal capabilities and validated output, and checked arithmetic with
  fuzzing in CI. Missing fuzzing of the image decoder is tracked as GUI-162 (#638).
