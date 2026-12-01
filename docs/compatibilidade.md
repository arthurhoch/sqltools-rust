# Compatibilidade com SQLTools 2.0 build 41

Referência de análise: menus em `SQLTools/SQLTools.rc`, ajuda em `SQLTools/hlp`, implementação em `SQLTools/SQLWorksheet` e `SQLTools/DbBrowser` do arquivo `sqlt.20-41.tar.bz2`.

| Área | Implementado | Paridade pendente |
| --- | --- | --- |
| Interface | Menus, duas toolbars com os ícones originais, guias e painel, régua, Courier New, Verdana, status e tema escuro opcional | MDI em cascata, divisão do editor e customização de toolbars e teclas |
| Arquivos e projetos | Abrir, salvar, salvar todos, recarregar, mover, arquivos recentes, busca por pasta, recuperação automática, snapshots e importação de .oe-workspace e .oe-snapshot | Escrita nos formatos legados, impressão, launcher e integração Git/SVN |
| Editor | Realce Oracle, numeração, marcadores, outline, busca e troca por regex, comentário, duplicação, mudança de caixa, autocomplete por palavras e objetos, templates PL/SQL do original, codificação Windows-1252 e Unicode, formatação DML | Seleção em bloco, ferramentas de coluna, comandos avançados de formatação PL/SQL e configuração do editor no nível do original |
| Sessão | Service name, SID, alias e descriptor TNS, SYSDBA/SYSOPER, perfis e importação do XML legado sem senhas, commit, rollback, modo de leitura, DBMS Output, estatísticas, timeout | Migração de senhas dos perfis legados e autenticações que exigem OCI, interrupção imediata de chamada Oracle |
| Script | Execução de seleção, instrução, a partir do cursor, passo a passo ou do script, PL/SQL, navegação até erros, binds e SQL*Plus `REM`, `PROMPT`, `DEFINE`, `UNDEFINE`, `VAR`, `PRINT`, `EXEC`, `CONNECT`, `DISCONNECT`, `SET DEFINE` e `SET SERVEROUTPUT` | Execução pelo binário externo SQL*Plus, sintaxes e tipos históricos completos, prompts interativos de substituição |
| Objetos | Listagem por schema, nome e tipo, visualizador, consulta rápida, contagem, metadados, código, erros, dependências, DDL, recycle bin e geração de scripts de transformação de tabelas heap | Transformação de tabelas com identidade, IOT, temporárias, de cluster ou externas, opções avançadas de exportação de schema, agrupamentos completos e ações de administração |
| Resultados | Paginação, seleção, cópia, exportação CSV/TSV, INSERTs, pivot, visualização de célula, histórico | Drag and drop de ranges, impressão e renderização HTML/XML no visualizador |
| Explain Plan | Saída do Oracle DBMS_XPLAN em uma aba nativa | Árvore interativa e propriedades por passo |

O driver thin determina a compatibilidade de rede. A suíte de integração usa Oracle Free 23. As versões históricas do Oracle e configurações legadas dependem de verificação específica.
