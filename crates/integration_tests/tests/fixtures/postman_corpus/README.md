# Postman v2.1 import corpus: sources and licences

Thirty Postman v2.1 collections published on GitHub, found with a GitHub code search for
`"schema.getpostman.com/json/collection/v2.1.0" extension:json`. Each file is a verbatim,
byte-for-byte copy of the upstream file at the pinned commit; nothing was edited, merged or
reconstructed. Only repositories whose `LICENSE` file was fetched at that commit and read
(MIT or Apache-2.0) were used. Files over 2 MB and files carrying real-looking tokens or keys
(JWTs, bearer tokens, long hex or base64 values) were skipped, not redacted. The corpus covers
bearer auth, nested folders, `formdata` and `file` bodies, raw JSON bodies, pre-request and
test scripts, and collection variables; the search found no permissively licensed collection
with a GraphQL body. `postman_corpus.rs` counts each file's requests from its raw `item`
arrays and compares that count with what the importer returns.

| File | Source (pinned commit) | Licence | Retrieved |
| --- | --- | --- | --- |
| `40-study_mobile.json` | https://github.com/40-Study/mobile/blob/f87342eba9f68eff022d55f34d64c39268b5d4a1/postman_test/user_org_roles.json | MIT (`LICENSE`) | 2026-12-05 |
| `gilbertgomez94_pyconco25-assistant-workshop.json` | https://github.com/GilbertGomez94/pyconco25-assistant-workshop/blob/ff95b64362e1500f28b0cad491f7477504804630/requests.json | MIT (`LICENSE`) | 2026-12-05 |
| `iroshperera_highway-ticket-management-system-micro-service.json` | https://github.com/IroshPerera/highway-ticket-management-system-micro-service/blob/ea66c9f53af0978927dc8368ce7068f6da48f66c/highway-ticket-management-system.postman_collection.json | MIT (`LICENSE`) | 2026-12-05 |
| `jpostman_jpostman.json` | https://github.com/JPostman/jpostman/blob/4150176c402d001d08fe8c03a2e836db82e9444c/jpostman-annotations/src/test/resources/annotation-test-nested-collection.json | MIT (`LICENSE`) | 2026-12-05 |
| `jeffm20501_ireporter.json` | https://github.com/JeffM20501/IReporter/blob/5ff4dd536fe1f25565afeadc70a29f35e05818d3/postman.json | MIT (`LICENSE`) | 2026-12-05 |
| `kaiyodev_familyconnect.json` | https://github.com/KaiyoDev/familyconnect/blob/6604d2bf5e8fff917d6e0342f56a7c988f7c7342/docs/testing/automation/familyconnect-postman-collection.json | MIT (`LICENSE`) | 2026-12-05 |
| `kronuz_xapiand.json` | https://github.com/Kronuz/Xapiand/blob/0a9104b191fecbbfaa4ff27cf23e5194169b8ad0/postman.json | MIT (`LICENSE`) | 2026-12-05 |
| `lukemwila_up-and-running-with-containers-in-aws.json` | https://github.com/LukeMwila/up-and-running-with-containers-in-aws/blob/408833eeb0745016c3c241334d8bcb28708f93f1/section-10/postman/MutliContainerToDoApp.postman_collection.json | MIT (`LICENSE`) | 2026-12-05 |
| `materialmodel_materialmodel-integrations.json` | https://github.com/MaterialModel/materialmodel-integrations/blob/48b737c8794715bb69e1ab2fb679619452d6d914/postman.json | MIT (`LICENSE`) | 2026-12-05 |
| `mohaiminuleraj_chat_app.json` | https://github.com/MohaiminulEraj/chat_app/blob/0db672c0871653dde9dbd8ea4a3c764b14d20dfc/postman_websocket_fixed.json | MIT (`LICENSE`) | 2026-12-05 |
| `nawfalrazouk7_ecole-platform-dev.json` | https://github.com/NawfalRAZOUK7/ecole-platform-dev/blob/bdcaa9120fc4fbdace2cadc2f2a8f64d040ff557/tests/postman/scenario_invoice_pdf_flow.postman_collection.json | MIT (`LICENSE`) | 2026-12-05 |
| `pullstackdeveloper_express-crud-sqlite3.json` | https://github.com/PullStackDeveloper/express-crud-sqlite3/blob/47d703557f828809167f830a5983b96e88cb92f6/postman.json | MIT (`LICENSE`) | 2026-12-05 |
| `rakuja_ase-lab.json` | https://github.com/RakuJa/ASE-LAB/blob/d1f0e7de2e3dd8d2192022a43d2b070fd324bc74/mockex.json | MIT (`LICENSE`) | 2026-12-05 |
| `rebolon_php-sf-flex-webpack-encore-vuejs.json` | https://github.com/Rebolon/php-sf-flex-webpack-encore-vuejs/blob/74a48217d176ceb2b97008f3d73b653057b14fd3/POSTMAN.json | MIT (`LICENSE`) | 2026-12-05 |
| `trietdinhduy_practice-software-testing.json` | https://github.com/TRIETDINHDUY/practice-software-testing/blob/856b6f78b874b1dfd3ffb005f52ea3ac09467a32/collection.json | MIT (`LICENSE`) | 2026-12-05 |
| `usepa_streamcatwebservices_public.json` | https://github.com/USEPA/StreamCatWebServices_Public/blob/4cf3d442d62f81c7cddfbc00a343fb1938f8f61d/postman_tests/streamcat_tests.json | MIT (`LICENSE`) | 2026-12-05 |
| `benrandall_idb.json` | https://github.com/benrandall/idb/blob/9dc0846267d2060b64c92bf1eda2155488fab13a/Postman.json | MIT (`LICENSE`) | 2026-12-05 |
| `bravecobra_k8s-dev-infrastructure.json` | https://github.com/bravecobra/k8s-dev-infrastructure/blob/adb085443cffb00a69c2ddc4a415f02ef785d79a/src/tests/k8s-dev-infrastructure.postman_collection.json | MIT (`LICENSE`) | 2026-12-05 |
| `bstraehle_ai-ml-dl.json` | https://github.com/bstraehle/ai-ml-dl/blob/d3498408109282659d63a0de1d88100b5272a4ab/projects/rest-apis/groq-api.postman_collection.json | Apache-2.0 (`LICENSE`) | 2026-12-05 |
| `buildbasekit_authkit-lite.json` | https://github.com/buildbasekit/AuthKit-Lite/blob/b8700ef191991de264483782dd4450c0fa7c80dd/AuthKit-Lite-API.postman_collection.json | MIT (`LICENSE`) | 2026-12-05 |
| `cosmasense_cosma.json` | https://github.com/cosmasense/cosma/blob/18780e12a5043b55ab1f437f6a12a97495727c8c/postman.json | MIT (`LICENSE`) | 2026-12-05 |
| `davidclevenger_broker-api.json` | https://github.com/davidclevenger/broker-api/blob/3d802910cd98b7309114298b7e130f64910fb6dc/postman.json | MIT (`LICENSE`) | 2026-12-05 |
| `gadfaria_express-sequelize-boilerplate.json` | https://github.com/gadfaria/express-sequelize-boilerplate/blob/b3aff40d71563bf6c2b2a0bd4db9ff4a0478b5da/postman.json | MIT (`LICENSE`) | 2026-12-05 |
| `guiigos_node-express-upload.json` | https://github.com/guiigos/node-express-upload/blob/80b2b4349b042763707cd74ba9b521de514de11e/postman.json | MIT (`LICENSE`) | 2026-12-05 |
| `herryg91_go-clean-architecture.json` | https://github.com/herryg91/go-clean-architecture/blob/bee458ae21a65ef6567a8398040b741a10217594/postman.json | MIT (`LICENSE`) | 2026-12-05 |
| `levoai_demo-apps.json` | https://github.com/levoai/demo-apps/blob/a7aaccabf2b962e65dd77086d35ab5a473ad85d3/crAPI/docs/crapi-payments.postman_collection.json | MIT (`LICENSE`) | 2026-12-05 |
| `optiv_rest-api-goat.json` | https://github.com/optiv/rest-api-goat/blob/d93d1d51b98655708bdd43f380ca3e8a789c6211/Postman.json | MIT (`LICENSE`) | 2026-12-05 |
| `rdelfin_idb.json` | https://github.com/rdelfin/idb/blob/43e46e955ccd25962bdc3ff29693702aaea67624/Postman.json | MIT (`LICENSE`) | 2026-12-05 |
| `roadrunner-php_birddog.json` | https://github.com/roadrunner-php/birddog/blob/bf5e5e298fdec953da41600ac03912c1ea6f5ff8/postman.json | MIT (`LICENSE`) | 2026-12-05 |
| `terrariumcloud_terrarium-lite.json` | https://github.com/terrariumcloud/terrarium-lite/blob/6b868a34dc1f77892229f74b5856ad231e1134b5/postman.json | Apache-2.0 (`LICENSE`) | 2026-12-05 |
