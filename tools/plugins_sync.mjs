import { createClient } from "@connectrpc/connect";
import { createGrpcTransport } from "@connectrpc/connect-node";
import { createPublicKey, verify as verifySignature } from "node:crypto";

import { Lucle } from "../src/gen/lucle_pb.ts";

import path from "node:path";
import { fileURLToPath } from "node:url";
import { mkdir, readFile, rename, rm, writeFile } from "node:fs/promises";

// --------------------------------------------------
// Configuration
// --------------------------------------------------

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const rootDir = path.resolve(__dirname, "..");

const outputDir = path.join(rootDir, "src-tauri", "plugins");
const stagingDir = `${outputDir}.tmp`;
const useColors = process.stdout.isTTY && !process.env.NO_COLOR;
const color = (code, value) => (useColors ? `\u001b[${code}m${value}\u001b[0m` : value);
const red = (value) => color("31", value);
const green = (value) => color("32", value);
const yellow = (value) => color("33", value);
const cyan = (value) => color("36", value);
const bold = (value) => color("1", value);

function readCredentials(args) {
  const credentials = {};

  for (let index = 0; index < args.length; index += 1) {
    const option = args[index];
    if (option !== "--username") {
      console.error(red(`Unknown argument: ${option}`));
      return null;
    }

    const value = args[index + 1];
    if (!value || value.startsWith("--")) {
      console.error(red(`Missing value for ${option}`));
      return null;
    }

    credentials[option.slice(2)] = value;
    index += 1;
  }

  if (!credentials.username) {
    console.error(
      yellow("Usage: pnpm plugins --username <username> (set SPARUS_PASSWORD in the environment)"),
    );
    return null;
  }

  return credentials;
}

async function readConfig() {
  const configPath = path.join(rootDir, "src-tauri", "Sparus.json");
  const config = JSON.parse(await readFile(configPath, "utf8"));
  const publicKey = config.plugins_public_key;
  const repository = config.repository_name;
  const rpcUrl = config.cms_url;
  const repositoryUrl = config.repository_url;

  if (typeof publicKey !== "string" || !publicKey.trim()) {
    console.error(red(`plugins_public_key is missing from ${configPath}`));
    return null;
  }
  if (typeof repository !== "string" || !repository.trim()) {
    console.error(red(`repository_name is missing from ${configPath}`));
    return null;
  }
  if (typeof rpcUrl !== "string" || !rpcUrl.trim()) {
    console.error(red(`cms_url is missing from ${configPath}`));
    return null;
  }
  if (typeof repositoryUrl !== "string" || !repositoryUrl.trim()) {
    console.error(red(`repository_url is missing from ${configPath}`));
    return null;
  }

  return { publicKey, repository, rpcUrl, repositoryUrl };
}

function safeName(value) {
  return value.replace(/[^a-zA-Z0-9._-]/g, "_");
}

function parseMinisignBase64(text, label) {
  const encoded = text
    .split(/\r?\n/)
    .filter(
      (line) =>
        line && !line.startsWith("untrusted comment:") && !line.startsWith("trusted comment:"),
    )[0];
  if (!encoded) {
    console.error(red(`Invalid Minisign ${label} encoding`));
    return null;
  }
  const bytes = Buffer.from(encoded, "base64");
  if (bytes.toString("base64").replace(/=+$/, "") !== encoded.replace(/=+$/, "")) {
    console.error(red(`Invalid Minisign ${label} encoding`));
    return null;
  }
  return bytes;
}

async function downloadPlugin(pluginName, token, publicKeyText, repositoryUrl) {
  const url = new URL(
    `/downloads/plugins/${encodeURIComponent(pluginName)}.zip`,
    repositoryUrl,
  );
  const archivePath = path.join(stagingDir, `${safeName(pluginName)}.zip`);
  const signaturePath = `${archivePath}.minisig`;
  const removeDownloadedFiles = () =>
    Promise.all([rm(archivePath, { force: true }), rm(signaturePath, { force: true })]);

  const downloadAndVerify = fetch(url, {
    headers: { authorization: `Bearer ${token}` },
  }).then(async (archiveResponse) => {
    if (!archiveResponse.ok) {
      console.error(
        red(
          `Failed to download ${path.basename(archivePath)}: ${archiveResponse.status} ${archiveResponse.statusText}`,
        ),
      );
      return false;
    }
    await writeFile(archivePath, Buffer.from(await archiveResponse.arrayBuffer()));

    const signatureResponse = await fetch(new URL(`${url}.minisig`), {
      headers: { authorization: `Bearer ${token}` },
    });
    if (!signatureResponse.ok) {
      console.error(
        red(
          `Failed to download ${path.basename(signaturePath)}: ${signatureResponse.status} ${signatureResponse.statusText}`,
        ),
      );
      return false;
    }
    await writeFile(signaturePath, Buffer.from(await signatureResponse.arrayBuffer()));

    const archive = await readFile(archivePath);
    const signatureText = await readFile(signaturePath, "utf8");
    const publicKeyBytes = parseMinisignBase64(publicKeyText, "public key");
    const signatureBytes = parseMinisignBase64(signatureText, "signature");
    if (!publicKeyBytes || !signatureBytes) return false;

    if (publicKeyBytes.length !== 42 || publicKeyBytes.subarray(0, 2).toString() !== "Ed") {
      console.error(red("Unsupported Minisign public key format (expected Ed25519)"));
      return false;
    }
    if (signatureBytes.length !== 74 || signatureBytes.subarray(0, 2).toString() !== "ED") {
      console.error(red(`Unsupported Minisign signature format for ${pluginName}`));
      return false;
    }
    if (!publicKeyBytes.subarray(2, 10).equals(signatureBytes.subarray(2, 10))) {
      console.error(red(`Minisign key ID mismatch for ${pluginName}`));
      return false;
    }

    const spkiPrefix = Buffer.from("302a300506032b6570032100", "hex");
    const key = createPublicKey({
      key: Buffer.concat([spkiPrefix, publicKeyBytes.subarray(10)]),
      format: "der",
      type: "spki",
    });
    if (!verifySignature(null, archive, key, signatureBytes.subarray(10))) {
      console.error(red(`Invalid Minisign signature: ${pluginName}`));
      return false;
    }
    return true;
  });

  return downloadAndVerify.then(
    async (verified) => {
      if (!verified) {
        await removeDownloadedFiles();
        return false;
      }
      await rm(signaturePath, { force: true });
      console.log(green(`[VERIFIED] ${pluginName}`));
      return true;
    },
    async (error) => {
      await removeDownloadedFiles();
      console.error(red(`[DOWNLOAD FAILED] ${pluginName}`), error);
      return false;
    },
  );
}

// --------------------------------------------------
// Main
// --------------------------------------------------

async function main() {
  const credentials = readCredentials(process.argv.slice(2));
  const password = process.env.SPARUS_PASSWORD;
  if (!credentials || !password) {
    if (credentials && !password) {
      console.error(red("SPARUS_PASSWORD is not set"));
    }
    process.exitCode = 1;
    return;
  }
  const { username } = credentials;
  const config = await readConfig();
  if (!config) {
    process.exitCode = 1;
    return;
  }
  const { publicKey, repository, rpcUrl, repositoryUrl } = config;

  console.log(cyan("=================================="));
  console.log(bold(cyan("       SPARUS PLUGIN LIST")));
  console.log(cyan("=================================="));

  console.log(`Repository: ${yellow(repository)}`);

  const transport = createGrpcTransport({
    baseUrl: rpcUrl,
  });

  const client = createClient(Lucle, transport);

  const user = await client.login({
    usernameOrEmail: username,
    password,
  });
  const token = user.token;

  if (!token) {
    console.error(red("Plugin sync login succeeded without returning a token"));
    process.exitCode = 1;
    return;
  }

  await rm(stagingDir, { recursive: true, force: true });
  await mkdir(stagingDir, { recursive: true });

  const response = await client.list_plugin_by_update_server(
    {
      path: repository,
      plugins: [],
      username,
    },
    {
      headers: { authorization: `Bearer ${token}` },
    },
  );

  console.log(`Found ${cyan(response.pluginsName.length)} plugins`);
  for (const pluginName of response.pluginsName) {
    console.log(cyan(`[DOWNLOAD] ${pluginName}`));
    const downloaded = await downloadPlugin(pluginName, token, publicKey, repositoryUrl);
    if (!downloaded) {
      process.exitCode = 1;
      return;
    }
  }

  await writeFile(path.join(stagingDir, ".gitkeep"), "");
  await rm(outputDir, { recursive: true, force: true });
  await rename(stagingDir, outputDir);

  console.log(green(`Successfully synchronized ${response.pluginsName.length} plugins`));
}

main().then(undefined, (error) => {
  console.error(red("[PLUGIN SYNC FAILED]"), error);
  process.exitCode = 1;
});
