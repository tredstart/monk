# Proposals

## Top-level required named lifetimes

```monk
bytes =
    using scratch
        (new []u8 4)
    end
end
```

Future behavior: accept this. Record `scratch` as a required named lifetime on
the top-level value's signature instead of rejecting unknown regions outside
functions. If no consumer provides `scratch`, reject at the program root.
