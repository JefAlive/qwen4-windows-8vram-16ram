# Benchmark - Qwen4-35B-A3B (IQ2_S)

- Gerado em: **2026-12-10 17:19:00**
- Servidor: `http://127.0.0.1:8081`
- Modelo (id): `qwen4-35b`
- Execucoes por cenario: 3 (valores = mediana)

## Resumo rapido

| Metrica | Valor |
|---|---|
| Geracao (decode) | 57.4 tokens/s |
| Leitura de contexto (prefill) | 996.4 tokens/s |
| Tempo ate o 1o token (TTFT) | 650 ms |
| Latencia total (resposta curta) | 5.07 s |
| VRAM em uso (pico) | 7.5 GB de 8 GB |

## Hardware (GPU e memoria)

| Item | Valor |
|---|---|
| GPU | #0 NVIDIA GeForce RTX 4060 Ti |
| Driver NVIDIA | 610.88 |
| VRAM total | 8 GB |
| VRAM em uso (pico no teste) | 7.5 GB |
| VRAM livre (fim do teste) | 0.3 GB |
| Temperatura (pico) | 54 C |
| Uso da GPU (pico) | 87 % |
| CPU | AMD Ryzen 9 7900 12-Core Processor |
| RAM do sistema | 15.1 GB |

## Modelo e contexto

| Item | Valor |
|---|---|
| Motor | RustingStrata |
| Arquivo | Qwen4-35B-A3B-GSQ-RCO-IQ2_S |
| Quantizacao | IQ2_S |
| Contexto (n_ctx) | 65536 tokens |
| Contexto de treino (n_ctx_train) | 1048576 tokens |
| Slots paralelos | 1 |
| Build do motor | rustingstrata 1.8.2 |

## Metricas por cenario

| Metrica | Curto (geracao) | Longo (prefill) | O que impacta no uso com agentes |
|---|---|---|---|
| TTFT - tempo ate o 1o token | 650 ms | 12106 ms | Quanto o agente demora para 'comecar a responder'. Alto TTFT = sensacao de travado a cada chamada. |
| Prefill - leitura do prompt | 64.9 tok/s | 996.4 tok/s | Velocidade de processar system prompt, arquivos e historico. Cai muito com contexto grande; define o quanto de codigo o agente pode receber. |
| Decode - geracao de tokens | 57.4 tok/s | 65.7 tok/s | Velocidade de escrever a resposta e as chamadas de ferramenta. Afeta o tempo total de tarefas com muitas etapas. |
| Latencia total | 5.07 s | 13.08 s | Tempo de ponta a ponta de uma resposta completa (prompt + geracao). |
| Tokens de entrada | 44 | 12043 | Tamanho do contexto enviado. Contextos maiores custam mais prefill. |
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
| 1 | 688 | 64.4 | 43.7 | 6.27 | 44 | 244 |
| 2 | 489 | 92.5 | 57.4 | 4.95 | 45 | 256 |
| 3 | 650 | 64.9 | 58 | 5.07 | 42 | 256 |

## Detalhe por execucao (longo / prefill)

| Run | TTFT (ms) | Prefill (tok/s) | Decode (tok/s) | Total (s) | In | Out |
|---|---|---|---|---|---|---|
| 1 | 13759 | 875.9 | 43.5 | 15.21 | 12040 | 63 |
| 2 | 12106 | 996.4 | 65.7 | 13.08 | 12043 | 64 |
| 3 | 11320 | 1065.3 | 77.4 | 12.15 | 12043 | 64 |

---

_Observacao: TTFT medido via streaming; prefill/decode usam os timings do proprio llama-server. Numeros variam com temperatura, outros apps usando a GPU e tamanho do contexto._
