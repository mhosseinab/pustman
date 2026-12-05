# Design fixtures

Synthetic data for the request, collection, environment and import screens. No API server is included and the `.example` hosts are deliberately non-live.

## Files

- `scenarios.json`: deterministic request outcomes (2xx, 4xx, 5xx, timeout, TLS failure, missing variable, cancelled, script error). Select by scenario ID instead of using random responses.
- `variable_resolution.json`: scope precedence, local/shared values, masking and secret references.
- `commerce_api.postman_collection.json`: a collection of six HTTP requests with saved response examples, valid against the Postman Collection v2.1 schema.
- `development.postman_environment.json`: non-live base URL and blank token. No credential is supplied.
- `post_response_tests.js`, `negative_auth_test.js`, `no_content_test.js`: example assertion scripts bound to the test profiles in `scenarios.json`.
- `openapi.yaml`: a small synthetic OpenAPI 3.1 contract.
- `import_example.curl.txt`: a non-live cURL example with a conspicuously fake token.

## Scenario interpretation

Never conflate the transport result, HTTP response and assertions. A transport failure has no HTTP status. A 200 response may have a failed assertion. An intentional 401 may pass a negative test. A 204 is a completed response with no body.

The default workbench is List orders with `status=processing&limit=20`. Each canned outcome names its test profile; the normal List orders profile runs four independent checks, while the expected-401 and 204 examples use their own scripts. Results are deterministic fixtures, not measurements from a live API.
