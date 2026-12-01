# SQLTools Rust

Cliente desktop local para Oracle, baseado no SQLTools 2.0 de Aleksey Kochetov e colaboradores. A interface usa egui com OpenGL nativo e mantém a estrutura do original: duas barras de ferramentas com os ícones do SQLTools 2.0, ferramentas de objetos e arquivos à esquerda, editor com régua e abas e resultados abaixo. O editor usa Courier New a 9 pt, e a grade usa Verdana a 8 pt quando as fontes estão instaladas. Em sistemas sem essas fontes, o aplicativo procura as famílias Liberation ou usa as fontes entregues com a biblioteca gráfica. A variável SQLTOOLS_FONTS_DIR permite indicar uma pasta de fontes instalada pelo usuário.

Usa o mesmo driver thin [oracledb 26.0.0-beta.6](https://crates.io/crates/oracledb/26.0.0-beta.6) do [DB MCP](https://github.com/arthurhoch/db-mcp). O aplicativo é escrito em Rust e conecta diretamente ao Oracle, sem Oracle Instant Client, WebView ou servidor local. O driver inclui AWS-LC transitivamente para TLS e a interface usa as bibliotecas gráficas e de janela do sistema.

## Executar

Baixe o artefato da sua plataforma em [Desktop builds](https://github.com/arthurhoch/sqltools-rust/actions/workflows/ci.yml). Os artefatos incluem um **SQLTools.app** para macOS Intel ou Apple Silicon, um **sqltools-rust.exe** para Windows x64 e um executável **sqltools-rust** para Linux x64. Abra o pacote externo do GitHub Actions e depois o arquivo compactado interno. O pacote macOS tem assinatura ad hoc.

Para compilar localmente, instale Rust via rustup. O projeto fixa a toolchain em `rust-toolchain.toml`. No Linux, use um ambiente gráfico X11 ou Wayland com OpenGL e um portal XDG para os diálogos de arquivos. Os pacotes de compilação para Ubuntu estão listados na CI.

```sh
cargo run --locked --release
cargo run --locked --release -- caminho/consulta.sql
```

Em **Session → Connect**, informe usuário, senha e destino. O diálogo aceita service name, SID e alias ou descriptor TNS. Use **Save** para guardar um perfil sem a senha ou **Import Profiles** para carregar os perfis de um arquivo XML legado.

- **F10** ou **Ctrl+Enter** executa a instrução atual. **F5** executa o script inteiro e **Ctrl+F5** executa a partir do cursor. Uma seleção delimita o texto executado. Use uma linha com `/` para separar blocos PL/SQL.
- **F9** abre o plano de execução. **F11** executa uma consulta rápida e **F12** abre o visualizador do objeto sob o cursor ou selecionado. **Esc** solicita cancelamento. O cancelamento é observado entre chamadas ao driver e durante a leitura dos resultados. A chamada em curso continua sujeita ao timeout.
- **Commit** e **Rollback** operam na sessão interativa. Os scripts também aceitam `COMMIT` e `ROLLBACK`. O Oracle aplica suas próprias regras de commit implícito para DDL.
- A lista de objetos oferece filtros por schema, nome e tipo. O visualizador exibe metadados, dependências, código-fonte e erros de compilação. Use **Load DDL** para abrir o script de um objeto.
- **Table Transformation Helper** gera uma worksheet com a reconstrução e cópia de dados de uma tabela heap, com o nome da tabela de backup e verificações de contagem. Revise o DDL gerado antes de executar.
- A grade pagina sem executar a consulta novamente. O menu **Grid** oferece cópia, exportação CSV/TSV, visualização transposta e geração de INSERTs. Valores longos têm uma prévia limitada.
- Use **File → Workspace** para salvar abas e textos como um workspace. **Snapshot** oferece salvamento rápido e cópia entre instâncias. O aplicativo abre arquivos legados .oe-workspace e .oe-snapshot, com texto autosalvo e marcadores. O histórico persistente é opcional. O autosave local pode conter o texto das worksheets abertas. Em scripts com senhas literais, mantenha o autosave desabilitado ou conecte pelo diálogo.

## Desenvolvimento

As cinco skills do DB MCP estão em [.agents/skills](.agents/skills), com a origem e as licenças registradas no [manifesto](.agents/skills/manifest.json). O adaptador Oracle mantém uma sessão em uma thread dedicada. O parser de scripts, os arquivos locais e a interface ficam em módulos separados.

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --all-targets --locked
```

A CI executa `tests/oracle_live.rs` com um Oracle Free isolado. Para rodar o mesmo teste localmente, crie uma instância descartável com o service `FREEPDB1` e o usuário `SQLTOOLS_TEST`, ajuste `SQLTOOLS_TEST_PORT` e `SQLTOOLS_TEST_PASSWORD` e execute:

```sh
cargo test --locked --test oracle_live -- --ignored
```

## Compatibilidade

O [inventário de paridade](docs/compatibilidade.md) compara o comportamento com o código e a ajuda de `sqlt.20-41.tar.bz2`.

Distribuído sob [GPLv3](LICENSE). O [SQLTools original](https://www.sqltools.net/sqltools.html) é de Aleksey Kochetov e colaboradores.
