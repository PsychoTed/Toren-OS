### Memory: pages that are promised

- The page allocator can promise free pages: they stay free, but only the holder of the promise can get them, and every other allocation fails as if they were gone. Nothing uses it yet. It is the first half of memory that is zeroed and mapped when it is first touched (ADR-0039, step 5).
