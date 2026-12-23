import { createClient } from "@connectrpc/connect";
import { createGrpcTransport } from "@connectrpc/connect-node";
import { verify as verifyEd25519, hashes as ed25519Hashes } from "@noble/ed25519";
import { blake2b } from "@noble/hashes/blake2.js";
import { sha512 } from "@noble/hashes/sha2.js";
import { unzipSync } from "fflate";

import { Lucle } from "../src/gen/lucle_pb.ts";

import path from "node:path";
import { fileURLToPath } from "node:url";
import { mkdir, readFile, rename, rm, writeFile } from "node:fs/promises";

// --------------------------------------------------
// Configuration
// --------------------------------------------------

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const rootDir = path.resolve(__dirname, "..");
ed25519Hashes.sha512 = sha512;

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
  if (!/^[a-zA-Z0-9_-][a-zA-Z0-9._-]*$/.test(value)) {
    throw new Error(`Invalid plugin name: ${value}`);
  }
  return value;
}

async function extractPlugin(archive, folderName) {
  const destination = path.join(stagingDir, safeName(folderName));
  const entries = unzipSync(archive);
  for (const [name, contents] of Object.entries(entries)) {
    const parts = name.split("/");
    if (name.startsWith("/") || name.includes("\\") || parts.some((part) => part === ".." || part.includes(":"))) {
      throw new Error(`Invalid archive path: ${name}`);
    }
    const target = path.join(destination, ...parts);
    if (name.endsWith("/")) {
      await mkdir(target, { recursive: true });
    } else {
      await mkdir(path.dirname(target), { recursive: true });
      await writeFile(target, contents);
    }
  }
  await mkdir(destination, { recursive: true });
}

function decodeMinisignBase64(encoded, label) {
  const bytes = Buffer.from(encoded, "base64");
  if (!encoded || bytes.toString("base64").replace(/=+$/, "") !== encoded.replace(/=+$/, "")) {
    throw new Error(`Invalid Minisign ${label} encoding`);
  }
  return bytes;
}

function verifyMinisignSignature(signatureText, archive, publicKeyText) {
  const publicKeyBytes = decodeMinisignBase64(publicKeyText.trim(), "public key");
  const signatureLines = signatureText.replace(/^\uFEFF/, "").split(/\r?\n/);
  const signatureIndex = signatureLines.findIndex((line) => line.startsWith("untrusted comment:"));
  if (signatureIndex < 0) {
    throw new Error("Invalid Minisign signature format");
  }
  const signatureBytes = decodeMinisignBase64(signatureLines[signatureIndex + 1], "signature");
  const trustedCommentLine = signatureLines[signatureIndex + 2];
  const globalSignatureBytes = decodeMinisignBase64(
    signatureLines[signatureIndex + 3],
    "global signature",
  );

  if (
    signatureIndex < 0 ||
    !trustedCommentLine?.startsWith("trusted comment: ") ||
    publicKeyBytes.length !== 42 ||
    publicKeyBytes.subarray(0, 2).toString() !== "Ed" ||
    signatureBytes.length !== 74 ||
    !["ED", "Ed"].includes(signatureBytes.subarray(0, 2).toString()) ||
    globalSignatureBytes.length !== 64
  ) {
    throw new Error("Unsupported or malformed Minisign signature");
  }

  const keyId = publicKeyBytes.subarray(2, 10);
  const signatureKeyId = signatureBytes.subarray(2, 10);
  if (!keyId.equals(signatureKeyId)) {
    throw new Error("Minisign key ID mismatch");
  }

  const publicKey = publicKeyBytes.subarray(10);
  const signature = signatureBytes.subarray(10);
  const algorithm = signatureBytes.subarray(0, 2).toString();
  const signedArchive = algorithm === "ED" ? blake2b(archive, { dkLen: 64 }) : archive;
  if (!verifyEd25519(signature, signedArchive, publicKey)) {
    throw new Error("Archive signature verification failed");
  }

  const trustedComment = Buffer.from(trustedCommentLine.slice("trusted comment: ".length), "utf8");
  const globalMessage = Buffer.concat([signature, trustedComment]);
  if (!verifyEd25519(globalSignatureBytes, globalMessage, publicKey)) {
    throw new Error("Trusted comment verification failed");
  }
}

async function downloadPlugin(pluginName, version, token, publicKeyText, repositoryUrl) {
  const filename = `${pluginName}_${version.startsWith("v") ? version : `v${version}`}.zip`;
  const url = new URL(`/downloads/plugins/${encodeURIComponent(filename)}`, repositoryUrl);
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
    verifyMinisignSignature(signatureText, archive, publicKeyText);
    return true;
  });

  return downloadAndVerify.then(
    async (verified) => {
      if (!verified) {
        await removeDownloadedFiles();
        return false;
      }
      await extractPlugin(await readFile(archivePath), path.parse(filename).name);
      await removeDownloadedFiles();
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
    baseUrl: "https://web.marlin-atlas.ts.net",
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
    const plugin = await client.get_plugin_version(
      { pluginName },
      { headers: { authorization: `Bearer ${token}` } },
    );
    const version = plugin.version.trim();
    if (!version) {
      console.error(red(`[VERSION MISSING] ${pluginName}`));
      process.exitCode = 1;
      return;
    }
    console.log(cyan(`[DOWNLOAD] ${pluginName} v${version}`));
    const downloaded = await downloadPlugin(pluginName, version, token, publicKey, repositoryUrl);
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
