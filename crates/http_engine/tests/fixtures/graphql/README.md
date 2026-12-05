# GraphQL introspection fixtures

Used by `src/graphql_schema_tests.rs`.

| File | Used by |
| --- | --- |
| `countries_introspection.json` | `introspect_parses_types_fields_args_and_descriptions`, `introspect_sends_request_auth_headers`, `oversized_schema_is_refused` |
| `deprecations_introspection.json` | `deprecated_fields_are_marked` |

## Provenance

- `countries_introspection.json`: the response of the public Countries API
  (`https://countries.trevorblades.com/graphql`, MIT, github.com/trevorblades/countries) to
  `graphql_schema::INTROSPECTION_QUERY`, captured 2026-12-04 and pretty-printed with `jq .`.
  The schema has no deprecations, hence the second file.
- `deprecations_introspection.json`: hand-written in the same shape, with a deprecated field and
  a deprecated enum value.
