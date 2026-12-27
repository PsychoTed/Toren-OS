### Fixed: the app library could not install Wine

- An app whose server had packed one of its files again was refused, because the file was a few bytes longer than the list
  of the app's files said. The limit is now what the file has unpacked, which was checked already.
