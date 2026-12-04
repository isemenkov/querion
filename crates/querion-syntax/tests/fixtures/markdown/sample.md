+++
title = "Sample"
+++

# Querion *editor*

A **fast** editor with `code spans`, ~~old~~ text and a [link](https://example.com "Home").
See [the guide][guide] and <https://example.org>. Escaped \*stars\* &amp; more.

## Install

1. Clone the repository.
2. Run `make install`.

- [ ] Write docs
- [x] Ship it

> Quoted *text* that
> spans two lines.

### Code

```rust
fn main() {
    println!("hi");
}
```

```ts
const answer: number = 42;
```

```py
def greet(who):
    return "hello " + who
```

```rust,ignore
let ignored = true;
```

``` {.python}
x = 1
```

```
plain fence
```

    indented code

Setext heading
--------------

| Key | Value |
|:----|------:|
| a   | *one* |

Text with <kbd>Ctrl</kbd> keys.

<!-- A comment -->

<div class="note">
Note
</div>

![logo](logo.png)

***

[guide]: https://example.com/guide "Guide"
