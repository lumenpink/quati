import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const { chromium } = require(process.env.PW_CORE_PATH || "/tmp/pw-quati/node_modules/playwright-core");

const ROOT = path.resolve(import.meta.dirname, "../..");
const BIN = path.join(ROOT, "target/debug/quati-server");
const CHROME = process.env.CHROME_BIN || "/usr/bin/google-chrome";

function waitForHealth(url, timeoutMs = 15000) {
  const start = Date.now();
  return new Promise((resolve, reject) => {
    const tick = async () => {
      try {
        const res = await fetch(`${url}/health`);
        if (res.ok) return resolve();
      } catch {}
      if (Date.now() - start > timeoutMs) {
        return reject(new Error("quati-server healthcheck timeout"));
      }
      setTimeout(tick, 150);
    };
    tick();
  });
}

async function main() {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "quati-e2e-"));
  const dbPath = path.join(tmp, "quati.db");
  const acervoDir = path.join(tmp, "acervo");
  const lessonDir = path.join(acervoDir, "cinematica");
  fs.mkdirSync(path.join(lessonDir, "questoes"), { recursive: true });

  fs.writeFileSync(
    path.join(lessonDir, "roteiro.toml"),
    `titulo = "Cinemática E2E"
tempo_segundos_padrao = 45

[[etapas]]
tipo = "slides"
arquivo = "slides.md"

[[etapas]]
tipo = "questao"
arquivo = "questoes/q01.md"
`,
  );

  fs.writeFileSync(
    path.join(lessonDir, "slides.md"),
    `+++
title = "Cinemática E2E"
+++

# Velocidade Média

A fórmula é $v_m = \\frac{\\Delta s}{\\Delta t}$.

::: notes
Segredo docente: dar 2 minutos para a turma.
:::
`,
  );

  fs.writeFileSync(
    path.join(lessonDir, "questoes/q01.md"),
    `+++
id = "q01"
tipo = "multipla_escolha"
pontos = 1000

[[alternativas]]
texto = "100 m"
correta = false

[[alternativas]]
texto = "200 m"
correta = true
+++

Um corpo com $v = 20\\text{ m/s}$ percorre em $10\\text{ s}$:

::: explicacao
Como $d = v \\cdot t$, temos $200\\text{ m}$.
:::
`,
  );

  const port = 39100 + Math.floor(Math.random() * 500);
  const baseUrl = `http://127.0.0.1:${port}`;

  // Start server once to run migrations cleanly, then seed teacher user
  const srv = spawn(BIN, [], {
    env: {
      ...process.env,
      QUATI_DB_URL: `sqlite://${dbPath}`,
      QUATI_BIND: `127.0.0.1:${port}`,
      QUATI_ACERVO_DIR: acervoDir,
    },
    stdio: ["ignore", "pipe", "pipe"],
  });

  const cleanup = () => {
    try { srv.kill("SIGTERM"); } catch {}
    fs.rmSync(tmp, { recursive: true, force: true });
  };

  try {
    await waitForHealth(baseUrl);

    // Seed teacher using sqlite3 + known PBKDF2-HMAC-SHA256 hash for "prof123"
    // Generated with pbkdf2 10000 rounds via python hashlib for fast E2E seed
    const pyHash = execFileSync("python3", [
      "-c",
      `import hashlib, base64, os
salt = os.urandom(16)
dk = hashlib.pbkdf2_hmac('sha256', b'prof123', salt, 10000, 32)
s_b64 = base64.b64encode(salt).decode().rstrip('=')
d_b64 = base64.b64encode(dk).decode().rstrip('=')
print(f"$pbkdf2-sha256$i=10000,l=32\${s_b64}\${d_b64}")`,
    ]).toString().trim();

    execFileSync("sqlite3", [
      dbPath,
      `INSERT INTO usuarios (id, username, nome_exibicao, password_hash, deve_trocar_senha, password_updated_at, papel, ativo, updated_at)
       VALUES ('doc1', 'prof', 'Prof. Lumen', '${pyHash}', 0, '2026-12-10T00:00:00Z', 'docente', 1, '2026-12-10T00:00:00Z');
       INSERT INTO turmas (id, nome, ano_letivo, updated_at) VALUES ('t713', '713', 2026, '2026-12-10T00:00:00Z');`,
    ]);

    const browser = await chromium.launch({
      executablePath: CHROME,
      headless: true,
      args: ["--no-sandbox", "--disable-gpu"],
    });

    try {
      const ctxDoc = await browser.newContext();
      const ctxProj = await browser.newContext();
      const ctxEst = await browser.newContext();

      // 1. Teacher logs in via /login UI
      const pageDoc = await ctxDoc.newPage();
      await pageDoc.goto(`${baseUrl}/login`);
      await pageDoc.fill("#u", "prof");
      await pageDoc.fill("#p", "prof123");
      await Promise.all([
        pageDoc.waitForURL(`${baseUrl}/`),
        pageDoc.click('#f-login button[type="submit"]'),
      ]);

      // 2. Teacher imports student via CSV and creates session from acervo/cinematica
      const csvRes = await pageDoc.evaluate(async () => {
        const r = await fetch("/api/admin/turmas/importar-csv", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            csv: "username;nome_exibicao;senha_inicial;turma\nana;Ana Silva;init123;713\n",
          }),
        });
        return r.json();
      });
      assert.equal(csvRes.importados, 1);

      const sessRes = await pageDoc.evaluate(async () => {
        const r = await fetch("/api/sessoes", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            turma_id: "t713",
            roteiro_slug: "cinematica",
          }),
        });
        return r.json();
      });
      const sid = sessRes.sessao_id;
      assert.ok(sid, "sessao_id should be created");

      // 3. Open teacher panel & projection screen
      await pageDoc.goto(`${baseUrl}/docente/${sid}`);
      await pageDoc.waitForSelector("#btn-avancar");

      // Copy teacher cookies to projection context
      const docCookies = await ctxDoc.cookies();
      await ctxProj.addCookies(docCookies);
      const pageProj = await ctxProj.newPage();
      await pageProj.goto(`${baseUrl}/projecao/${sid}`);

      // 4. Student logs in via /login?next=/sala/{sid} -> forced first-access password change!
      const pageEst = await ctxEst.newPage();
      await pageEst.goto(`${baseUrl}/login?next=/sala/${sid}`);
      await pageEst.fill("#u", "ana");
      await pageEst.fill("#p", "init123");
      await pageEst.click('#f-login button[type="submit"]');
      await pageEst.waitForSelector("#f-senha:not(.hidden)");
      await pageEst.fill("#sn", "ana-nova-123");
      await Promise.all([
        pageEst.waitForURL(`${baseUrl}/sala/${sid}`),
        pageEst.click('#f-senha button[type="submit"]'),
      ]);
      await pageEst.waitForFunction(
        () => document.getElementById("status")?.textContent?.includes("Fase:"),
      );

      // 5. Teacher advances slide -> verify MathML + notes isolation
      await pageDoc.click("#btn-avancar");
      await pageDoc.waitForFunction(
        () => document.getElementById("notas")?.textContent?.includes("Segredo docente"),
      );
      await pageEst.waitForFunction(
        () => document.getElementById("stage")?.innerHTML?.includes("<math"),
      );
      await pageProj.waitForFunction(
        () => document.getElementById("proj")?.innerHTML?.includes("<math"),
      );

      const estHtml = await pageEst.content();
      const projHtml = await pageProj.content();
      assert.ok(!estHtml.includes("Segredo docente"), "student UI leaked teacher notes");
      assert.ok(!projHtml.includes("Segredo docente"), "projection UI leaked teacher notes");

      // 6. Teacher goes to question stage and opens question
      await pageDoc.click("#btn-ir-q");
      await pageDoc.waitForTimeout(100);
      await pageDoc.click("#btn-abrir-q");

      await pageEst.waitForSelector("#opcoes button.opt");
      await pageEst.waitForSelector("#timer-wrap:not(.hidden)");
      await pageEst.click('#opcoes button.opt:has-text("200 m")');
      await pageEst.waitForFunction(
        () => document.getElementById("status")?.textContent?.includes("Resposta registrada"),
      );

      // 7. Teacher closes question & ends session -> verify reports
      await pageDoc.click("#btn-enc-q");
      await pageEst.waitForFunction(
        () => document.getElementById("status")?.textContent?.includes("Questão encerrada"),
      );
      await pageDoc.click("#btn-enc-s");
      await pageProj.waitForFunction(
        () => document.getElementById("proj")?.textContent?.includes("Aula Encerrada"),
      );

      const csvReport = await pageDoc.evaluate(async (id) => {
        const r = await fetch(`/api/sessao/${id}/relatorios/notas.csv`);
        return r.text();
      }, sid);
      assert.ok(csvReport.includes("ana;Ana Silva;;1;q01;true;"));

      const mdReport = await pageDoc.evaluate(async (id) => {
        const r = await fetch(`/api/sessao/${id}/relatorios/diagnostico.md`);
        return r.text();
      }, sid);
      assert.ok(mdReport.includes("Acerto: 1/1 (100.0%)"));

      console.log("PLAYWRIGHT E2E PASSED ALL CHECKS!");
    } finally {
      await browser.close();
    }
  } finally {
    cleanup();
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
