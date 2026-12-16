# quati

Sistema offline-first de slides e quizzes em tempo real para sala de aula

## Precache de mídia (#17, #19)

Para a turma não disputar o ar na hora da pergunta, a mídia da sessão é
distribuída antes, em segundo plano: o servidor publica um manifesto com
sha-256 de cada asset (e de cada segmento, em assets grandes), o cliente do
estudante baixa com jitter e limite de taxa por cliente, confere os hashes e
guarda em Cache Storage; na exibição, o vídeo toca do cache local. O painel
docente acompanha a prontidão da turma (prontos/total) e clientes atrasados
recebem a versão leve da pergunta. Ajustes por ambiente:

- `QUATI_PRECACHE_TAXA_KBPS` — taxa máxima por cliente (padrão 512 KiB/s)
- `QUATI_PRECACHE_JITTER_MS` — jitter máximo de início por cliente (padrão 4000 ms)
- `QUATI_PRECACHE_LIMIAR` — portão de prontidão da turma, em % (padrão 90)
- `QUATI_PRECACHE_SEGMENTO_BYTES` — tamanho do segmento (padrão 512 KiB)
- `QUATI_PRECACHE_SEGMENTAR_ACIMA_BYTES` — segmentar assets acima de (padrão 1 MiB)

## Endereços de acesso (#22)

Ao levantar, além da linha do bind, o servidor imprime uma URL por
interface de rede não-loopback, com a porta efetiva — é esse endereço
que a turma usa para entrar:

```
quati-server listening on http://0.0.0.0:3000
  alunos: http://192.168.0.10:3000
  alunos: http://10.0.0.5:3000
```

Se nenhuma interface externa for encontrada, o servidor avisa que só o
acesso local está disponível, em vez de deixar o `0.0.0.0` como única
pista.

## Publicação do binário Android (#20)

A CI publica o `quati-server` (aarch64-linux-android) no registro de
pacotes genéricos da Gambi a cada push na main, sob a versão do arquivo
`VERSION` (calculada pelo cccp, sem o metadado `+...`). O passo de
publicação é idempotente: ele remove o arquivo versionado antes do PUT
— o Forgejo rejeita PUT sobre arquivo existente, e republicar a mesma
versão não pode quebrar a esteira (regressão do run 14, coberta por
`crates/quati-server/tests/m4_publish_idempotency_tests.rs`).

## Conformidade GOST

Este projeto adota a norma **[GOST](https://gost.2lp.in)** e o perfil **[Lilya](https://lilya.2lp.in)** (`2.3.0`).
- **Linguagens:** `rust`
- **Licença:** `Apache-2.0`

```bash
cccp check --strict
```

Desenvolvido com carinho travesti e rigor de engenharia no ecossistema [lumen.pink](https://lumen.pink).
