# Board "New workspace — already a workspace" (25:3459 / window 25:3325): the target
# ~/work/commerce-api is made a workspace (its pustman.json is what the form checks).
printf '{}\n' > "$run/home/work/commerce-api/pustman.json"
source "$here/fixtures/10-workspace/open-form.inc"
click 640 304
type_text "Commerce API"
hover 1000 650
settle 1.5
