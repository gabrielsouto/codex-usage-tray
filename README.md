# codex-usage-tray

Ícone na bandeja do Windows (perto do relógio) que mostra o uso das janelas de cota do OpenAI Codex, quanto tempo falta para o reset e, quando disponíveis, créditos e resets acumulados — sem precisar abrir a página de uso toda hora. Pelo menu do ícone, abre também uma página local com gráficos do seu uso do Codex CLI.

> Projeto irmão do [claude-usage-tray](https://github.com/gabrielsouto/claude-usage-tray), mas usando a interface suportada do **Codex app-server** em vez de ler/copiar tokens de autenticação.

![Página de gráficos de uso do codex-usage-tray](docs/screenshots/dashboard-light.png)

## O que ele faz

- O anel externo mostra o consumo da janela mais curta disponível (geralmente 5 horas). Ele se preenche conforme o uso e muda de verde para amarelo e depois para vermelho nos limites configurados. Um anel todo cinza indica erro ao consultar o Codex.
- O símbolo no centro mostra o ritmo semanal. O **círculo verde** indica que o consumo está no ritmo ou abaixo dele. O **triângulo amarelo** indica que o consumo está acima do ritmo, mas ainda dentro da meta do dia. O **X vermelho** indica que o consumo passou da meta. Sem dados de ritmo ou com `icon_pace_dot` desativado, o centro fica vazio e o anel mantém a espessura original.

  ![Círculo verde, triângulo amarelo, X vermelho e anel cinza sem símbolo](docs/screenshots/icon-states.png)

  *Nos três primeiros exemplos, o anel mostra o mesmo consumo de 52%. Apenas o ritmo semanal muda. O último exemplo mostra um erro de consulta.*

- Tooltip com cada janela que o Codex realmente retornar, por exemplo:
  - `5h: 34% usado · reseta 20:00 (2h13)`
  - `7d: 44% usado · reseta 13/08 09:00 (3d13h)`
  - `ritmo 47% (▼3) · meta 57% (+13)`
- Quando o Codex informa uma janela de 7 dias com horário de reset, o app distribui a cota semanal em partes iguais de aproximadamente 14,3% por dia. **Ritmo** é quanto você teria usado *até agora* gastando por igual (sobe cerca de 0,6 ponto por hora). O número entre parênteses mostra a diferença (`▼3` = 3 pontos abaixo, `▲6` = 6 acima, `●` = no ritmo). **Meta** é quanto você pode ter usado até o *fim do dia*. O número entre parênteses mostra quanto ainda cabe hoje (`+13`) ou quanto você passou (`-2`). Os dias começam no horário do reset semanal.
- Não presume que `primary` seja sempre 5h. A identificação é feita por `windowDurationMins`, porque o backend pode retornar apenas a janela semanal em alguns cenários.
- Mostra saldo de créditos quando o backend o fornece. O tooltip do Windows tem no máximo ~127 caracteres: se tudo não couber, a contagem regressiva da janela semanal é omitida (a data continua) e, em último caso, as linhas extras ficam de fora.
- Mostra quantidade de rate-limit resets disponíveis quando o backend o fornece.
- Notificações do Windows ao cruzar limiares de uso e quando uma nova janela começa.
- Menu (clique direito): atualizar agora, ver gráficos de uso, abrir página de uso do Codex, abrir configurações, sair.
- Gráficos de uso do Codex CLI numa página local (veja abaixo).
- Português ou inglês, com detecção automática do idioma do Windows.

## Gráficos de uso

Clique com o botão direito no ícone e escolha **Ver gráficos de uso**. O app lê as sessões que o Codex CLI salva em `%USERPROFILE%\.codex\sessions` e `%USERPROFILE%\.codex\archived_sessions` (ou em `%CODEX_HOME%`, se definido), gera a página `%APPDATA%\codex-usage-tray\usage.html` e a abre no navegador. Nada é enviado para fora, e a página funciona offline.

- **Resumo:** custo estimado pelo preço da API da OpenAI, requisições ao modelo, sessões e tokens (saída, entrada sem cache, entrada em cache).
- **Por dia**, empilhado por modelo, com a opção de ver como tabela.
- **Por hora do dia**, no horário local.
- **Por modelo**, **por projeto** (a pasta de trabalho de cada sessão) e as **maiores sessões**.
- **Filtros** de período (hoje, 7, 30 e 90 dias, tudo), de modelo e de métrica (custo, tokens de saída, todos os tokens). Passe o mouse sobre as barras para ver os detalhes, inclusive os tokens de raciocínio.
- Segue o tema claro ou escuro do Windows.

![Gráficos por projeto e maiores sessões, no tema escuro](docs/screenshots/dashboard-dark.png)

*As imagens usam dados fictícios.*

O custo é quanto o uso custaria pela API, não o que você paga na assinatura do ChatGPT. Ele usa a tabela de preços em `src/history.rs` (preço padrão, contexto curto); modelos que não estão na tabela aparecem com "sem preço conhecido". Tarefas do Codex na nuvem e o uso no chatgpt.com não aparecem, porque não ficam salvos no computador. A primeira leitura pode levar alguns segundos; depois, o app guarda um cache em `%APPDATA%\codex-usage-tray\history-cache.json` e só relê os arquivos que mudaram.

Para gerar a página sem abrir a bandeja:

```
codex-usage-tray.exe --dashboard
```

Com `--no-open`, o app só grava o arquivo, sem abrir o navegador.

## Como ele obtém os dados

O app inicia uma instância curta de:

```text
codex app-server --stdio
```

faz o handshake JSON-RPC oficial do app-server e chama:

```text
account/rateLimits/read
```

A resposta do Codex contém, entre outros campos, `usedPercent`, `windowDurationMins`, `resetsAt`, `credits`, `planType` e os rate-limit reset credits disponíveis.

### Por que usar app-server?

O `codex-usage-tray` **não lê `~/.codex/auth.json`, não copia access tokens e não implementa OAuth/refresh token**. Autenticação, armazenamento seguro e renovação de credenciais continuam sendo responsabilidade do próprio Codex instalado na máquina.

Isso também evita depender diretamente de endpoints privados como `/backend-api/wham/usage`.

## Requisitos

- Windows 10/11.
- Codex CLI instalado e disponível como `codex` no `PATH`.
- Codex logado com uma conta ChatGPT para a qual `account/rateLimits/read` retorne limites de uso.
- Para compilar: Rust 1.75+.

Teste primeiro no terminal:

```powershell
codex --version
```

## Instalação

### Compilar

```powershell
cargo build --release
```

O executável será criado em:

```text
target\release\codex-usage-tray.exe
```

### Iniciar com o Windows

Pressione `Win+R`, digite `shell:startup` e coloque um atalho do `codex-usage-tray.exe` nessa pasta.

## Configuração

O arquivo fica em:

```text
%APPDATA%\codex-usage-tray\config.json
```

Ele é criado automaticamente na primeira execução.

| Campo | Padrão | Descrição |
|---|---:|---|
| `language` | `"auto"` | `"pt"`, `"en"` ou `"auto"` |
| `poll_interval_secs` | `180` | Intervalo entre consultas, mínimo efetivo de 60 s |
| `request_timeout_secs` | `20` | Timeout para handshake + leitura do app-server |
| `notify_thresholds` | `[50,80,95]` | Percentuais que disparam notificações |
| `notify_on_reset` | `true` | Notifica quando o uso cai indicando nova janela |
| `icon_yellow_at` | `60` | Percentual em que o anel fica amarelo |
| `icon_red_at` | `85` | Percentual em que o anel fica vermelho |
| `icon_pace_dot` | `true` | Mostra o símbolo de ritmo semanal no centro do ícone |
| `codex_command` | `"codex"` | Comando ou caminho do Codex CLI |

## Arquitetura

```text
src/
├─ app.rs       bandeja, menu e polling
├─ config.rs    configuração local
├─ dashboard.html página de gráficos (preenchida por history.rs)
├─ history.rs   leitura das sessões locais do Codex e custo estimado
├─ i18n.rs      português/inglês
├─ icon.rs      desenho do anel
├─ notify.rs    notificações do Windows
├─ pace.rs      ritmo semanal
├─ state.rs     tooltip, limiares e detecção de reset
└─ usage.rs     cliente JSON-RPC do `codex app-server`
```

## Observações

- Os dados exibidos são exatamente os buckets que o backend do Codex fornecer. Nem toda conta/plano necessariamente retorna duas janelas.
- O app prefere `rateLimitsByLimitId.codex` quando disponível e usa `rateLimits` como fallback de compatibilidade.
- O app-server é uma interface do Codex e pode evoluir. O parser evita depender da ordem `primary`/`secondary`, mas mudanças de protocolo podem exigir atualização.
- O ícone e as notificações não alteram nem consomem resets acumulados; o projeto apenas lê o estado de uso.

## Licença

MIT
