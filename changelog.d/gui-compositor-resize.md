### Compositor configure and resize

- Keep the previous frame visible until a matching configure is acknowledged
  by a valid submission. Retry unanswered configures with the same serial.
- Keep trusted close prompts under compositor control and route confirmation
  to the selected window.
