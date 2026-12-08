# Benchmark - Qwen4-35B-A3B (UD-IQ2_XXS)

- Gerado em: **2026-12-08 19:21:27**
- Servidor: `http://127.0.0.1:8081`
- Modelo (id): `qwen4-35b`
- Execucoes por cenario: 3 (valores = mediana)

## Resumo rapido

| Metrica | Valor |
|---|---|
| Geracao (decode) | 70.5 tokens/s |
| Leitura de contexto (prefill) | 1491.9 tokens/s |
| Tempo ate o 1o token (TTFT) | 406 ms |
| Latencia total (resposta curta) | 4.04 s |
| VRAM em uso (pico) | 7.4 GB de 8 GB |

## Hardware (GPU e memoria)

| Item | Valor |
|---|---|
| GPU | #0 NVIDIA GeForce RTX 4060 Ti |
| Driver NVIDIA | 610.88 |
| VRAM total | 8 GB |
| VRAM em uso (pico no teste) | 7.4 GB |
| VRAM livre (fim do teste) | 0.4 GB |
| Temperatura (pico) | 58 C |
| Uso da GPU (pico) | 88 % |
| CPU | AMD Ryzen 9 7900 12-Core Processor |
| RAM do sistema | 15.1 GB |

## Modelo e contexto

| Item | Valor |
|---|---|
| Motor | llama.cpp |
| Arquivo | Qwen4-35B-A3B-UD-IQ2_XXS |
| Quantizacao | UD-IQ2_XXS |
| Contexto (n_ctx) | 65536 tokens |
| Contexto de treino (n_ctx_train) | 1048576 tokens |
| Slots paralelos | 1 |
| Build llama.cpp | rustingstrata 1.8.0 |

## Metricas por cenario

| Metrica | Curto (geracao) | Longo (prefill) | O que impacta no uso com agentes |
|---|---|---|---|
| TTFT - tempo ate o 1o token | 406 ms | 8086 ms | Quanto o agente demora para 'comecar a responder'. Alto TTFT = sensacao de travado a cada chamada. |
| Prefill - leitura do prompt | 106.6 tok/s | 1491.9 tok/s | Velocidade de processar system prompt, arquivos e historico. Cai muito com contexto grande; define o quanto de codigo o agente pode receber. |
| Decode - geracao de tokens | 70.5 tok/s | 69 tok/s | Velocidade de escrever a resposta e as chamadas de ferramenta. Afeta o tempo total de tarefas com muitas etapas. |
| Latencia total | 4.04 s | 8.97 s | Tempo de ponta a ponta de uma resposta completa (prompt + geracao). |
| Tokens de entrada | 43 | 12042 | Tamanho do contexto enviado. Contextos maiores custam mais prefill. |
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
| 1 | 666 | 64.8 | 45.7 | 6.27 | 43 | 256 |
| 2 | 406 | 106.6 | 70.5 | 4.04 | 43 | 256 |
| 3 | 297 | 152.4 | 75.8 | 3.68 | 45 | 256 |

## Detalhe por execucao (longo / prefill)

| Run | TTFT (ms) | Prefill (tok/s) | Decode (tok/s) | Total (s) | In | Out |
|---|---|---|---|---|---|---|
| 1 | 8866 | 1360.4 | 59 | 9.95 | 12041 | 64 |
| 2 | 8086 | 1491.9 | 69 | 8.97 | 12042 | 61 |
| 3 | 7745 | 1557.6 | 93.5 | 8.43 | 12042 | 64 |

---

_Observacao: TTFT medido via streaming; prefill/decode usam os timings do proprio llama-server. Numeros variam com temperatura, outros apps usando a GPU e tamanho do contexto._
