# Benchmark - Qwen4-35B-A3B (IQ2_S)

- Gerado em: **2026-12-17 17:29:55**
- Servidor: `http://127.0.0.1:8081`
- Modelo (id): `qwen4-35b`
- Execucoes por cenario: 3 (valores = mediana)

## Resumo rapido

| Metrica | Valor |
|---|---|
| Geracao (decode) | 82.2 tokens/s |
| Leitura de contexto (prefill) | 1328.9 tokens/s |
| Tempo ate o 1o token (TTFT) | 542 ms |
| Latencia total (resposta curta) | 3.66 s |
| VRAM em uso (pico) | 7.1 GB de 8 GB |

## Hardware (GPU e memoria)

| Item | Valor |
|---|---|
| GPU | #0 NVIDIA GeForce RTX 4060 Ti |
| Driver NVIDIA | 610.88 |
| VRAM total | 8 GB |
| VRAM em uso (pico no teste) | 7.1 GB |
| VRAM livre (fim do teste) | 0.7 GB |
| Temperatura (pico) | 57 C |
| Uso da GPU (pico) | 100 % |
| CPU | AMD Ryzen 9 7900 12-Core Processor |
| RAM do sistema | 15.1 GB |

## Modelo e contexto

| Item | Valor |
|---|---|
| Motor | RustingStrata |
| Arquivo | Qwen4-35B-A3B-QUASAR-IQ2_S |
| Quantizacao | IQ2_S |
| Contexto (n_ctx) | 65536 tokens |
| Contexto de treino (n_ctx_train) | 1048576 tokens |
| Slots paralelos | 1 |
| Build do motor | rustingstrata 1.8.6 |

## Metricas por cenario

| Metrica | Curto (geracao) | Longo (prefill) | O que impacta no uso com agentes |
|---|---|---|---|
| TTFT - tempo ate o 1o token | 542 ms | 9079 ms | Quanto o agente demora para 'comecar a responder'. Alto TTFT = sensacao de travado a cada chamada. |
| Prefill - leitura do prompt | 79.9 tok/s | 1328.9 tok/s | Velocidade de processar system prompt, arquivos e historico. Cai muito com contexto grande; define o quanto de codigo o agente pode receber. |
| Decode - geracao de tokens | 82.2 tok/s | 79.9 tok/s | Velocidade de escrever a resposta e as chamadas de ferramenta. Afeta o tempo total de tarefas com muitas etapas. |
| Latencia total | 3.66 s | 9.88 s | Tempo de ponta a ponta de uma resposta completa (prompt + geracao). |
| Tokens de entrada | 44 | 12041 | Tamanho do contexto enviado. Contextos maiores custam mais prefill. |
| Tokens de saida | 256 | 64 | Quantidade gerada no teste; define o quanto do decode foi exercitado. |

## Legenda das metricas (impacto no dia a dia com agentes)

- **TTFT (Time To First Token)** - tempo entre enviar o prompt e receber o primeiro token. Impacto: define a responsividade percebida. Em fluxos com agente que faz varias chamadas, um TTFT alto se acumula e faz tudo parecer lento.
- **Prefill / Prompt processing (tokens/s)** - velocidade com que o modelo 'le' o contexto antes de gerar. Impacto: prompts de sistema grandes, varios arquivos e historico longo aumentam o prefill. Se essa taxa for baixa, usar contexto grande custa caro em tempo.
- **Decode / Generation (tokens/s)** - velocidade com que o modelo gera tokens novos. Impacto: determina quao rapido o agente escreve respostas e chamadas de ferramentas. E a metrica que mais pesa em tarefas longas de codigo.
- **Latencia total** - tempo completo do pedido (prefill + decode). Impacto: e o tempo que voce espera por uma resposta inteira.
- **n_ctx (janela de contexto)** - maximo de tokens que o modelo consegue enxergar de uma vez. Impacto: quanto codigo, documentacao e historico o agente consegue manter. Estourar o limite = perda de contexto e erros.
- **VRAM (memoria da GPU)** - memoria ocupada pelo modelo e pelo cache KV. Impacto: se encher, partes vao para a RAM/CPU e a velocidade despenca. Deixar folga evita travamentos com o Windows.
- **Tokens de entrada / saida** - tamanho do que foi enviado e gerado no teste. Ajuda a comparar execucoes e a dimensionar custo de contexto.

## Detalhe por execucao (curto / geracao)

| Run | TTFT (ms) | Prefill (tok/s) | Decode (tok/s) | Total (s) | In | Out |
|---|---|---|---|---|---|---|
| 1 | 570 | 77.7 | 53.8 | 5.33 | 44 | 256 |
| 2 | 542 | 79.9 | 82.2 | 3.66 | 43 | 256 |
| 3 | 394 | 115 | 89.1 | 3.27 | 45 | 256 |

## Detalhe por execucao (longo / prefill)

| Run | TTFT (ms) | Prefill (tok/s) | Decode (tok/s) | Total (s) | In | Out |
|---|---|---|---|---|---|---|
| 1 | 9688 | 1247 | 63 | 10.69 | 12041 | 63 |
| 2 | 9079 | 1328.9 | 79.9 | 9.88 | 12042 | 64 |
| 3 | 8860 | 1361.2 | 89.9 | 9.57 | 12040 | 64 |

---

_Observacao: TTFT medido via streaming; prefill/decode usam os timings do proprio llama-server. Numeros variam com temperatura, outros apps usando a GPU e tamanho do contexto._
