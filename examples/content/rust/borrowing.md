---
id: 3e81aa10-rust-borrowing
tags: [rust, programming]
---
# Borrowing rules

At any given time you can have **either**:

- one mutable reference (`&mut T`), **or**
- any number of shared references (`&T`).

References must always be valid.

```rust
let mut s = String::from("hi");
let r1 = &s;
let r2 = &s;     // fine
// let r3 = &mut s; // error: already borrowed as shared
println!("{r1} {r2}");
```
