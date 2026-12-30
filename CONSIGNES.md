# Portage Node -> Rust du serveur MCP Discord : consignes communes

Source Node (LECTURE SEULE, ne rien y modifier) : `C:/Users/Deamon/Desktop/Backup/Serveur MCP/serveur_discord/src`
Cible Rust : `C:/Users/Deamon/Desktop/Backup/Mcp_discord_rust`

## À lire d'abord côté Rust
`src/app.rs`, `src/js.rs`, `src/error.rs`, `src/store.rs`, `src/discord/rest.rs`, `src/tools/mod.rs`, `src/logos.rs`.
Schémas exacts des outils : `contract/tools.json`. Les arguments arrivent DÉJÀ validés et complétés de leurs défauts.

## Règles de portage
- Même texte de sortie que Node, au caractère près (emojis, accents, sauts de ligne). C'est la priorité.
- Tout passe par du JSON brut (`serde_json::Value`, ordre des clés préservé) et l'API REST Discord v10. Convertir
  les noms discord.js vers ceux de l'API (`iconURL` -> `icon_url`, `customId` -> `custom_id`, dates en ISO, etc.).
  Omettre les champs absents plutôt que d'envoyer null. Appeler `app.ensure_connected()?` au moment où Node appelait
  `ensureDiscordConnection()`.
- Identifiants dans un chemin d'API : toujours via les méthodes de `App` ou `app::snowflake()`.
- Longueurs, troncatures, padding : UTF-16 via `js::len`, `js::truncate`, `js::pad_end`. Ne jamais indexer une `str` par octet.
- Ne porter QUE le code atteignable depuis l'outil. Pas de code mort, pas de « au cas où ».
- Un `catch` Node qui renvoie du texte devient un `Ok(texte)` ; une exception non rattrapée devient `Err`.
- Si un comportement Node est clairement cassé (plante toujours, champ oublié), corrige-le au plus simple et signale-le.
  Dans le doute, garde le comportement Node et signale-le aussi.
- Pas de `unwrap()`/`expect()`/indexation pouvant paniquer sur des données externes (`value["x"]` sur Value en lecture est sûr).
- Rust 2024 idiomatique et concis, commentaires en français seulement quand le « pourquoi » n'est pas évident.
  Lignes de 120 max. Journal : `tracing`, sans jamais y mettre jeton, jeton d'interaction ou URL de webhook.
- Regex compilées une fois (`std::sync::LazyLock`).

## Limites strictes
- N'écris que dans TES fichiers (liste dans ta mission). Besoin d'un changement ailleurs (socle, Cargo.toml) ?
  Ne le fais pas : contourne et signale-le dans ton rapport.
- Ne lis jamais le `.env`, n'utilise aucun jeton, n'appelle jamais Discord, ne démarre pas le serveur Node.
  Tu peux exécuter des fonctions TS pures isolément pour comparer des sorties (loader tsx dans node_modules du projet Node),
  sans rien écrire dans le projet Node.
- Pas de sous-agents, pas de git.

## Compilation : la machine est saturée par d'autres projets
- Un seul dossier `target` partagé. Vérifie avec `cargo check --lib -j 2` et teste avec `cargo test --lib -j 2 TON_MODULE::`.
  Écris l'essentiel de ton code avant de compiler. Lance en arrière-plan si cela dépasse 2 min. N'utilise pas d'autre target.
- D'autres agents éditent d'autres fichiers en même temps : ignore les erreurs situées hors de tes fichiers. Si elles
  empêchent tes tests de se lancer, attends un peu puis réessaie.
- Ajoute des tests unitaires ciblés (`#[cfg(test)]`) sur la logique pure : sorties de référence, cas limites UTF-16.

## Rapport final (court)
Fichiers écrits, résultat réel de check/tests, bugs Node corrigés, écarts restants, demandes de changement du socle.
