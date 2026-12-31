# discord-mcp (Rust / litemcp)

Réécriture complète en Rust du serveur MCP Discord (`discord-mcp-server`), bâtie sur `litemcp` 0.13, `reqwest`, `twilight-gateway` et `resvg`.

- **25 outils MCP `discord_*`** organisés par domaine (inspirés de la clarté de `mcp-discord` v1.5.4 + embeds avancés, logos, passerelle temps réel).
- Gestionnaire d'interactions Discord en temps réel (`INTERACTION_CREATE` : boutons, menus, sondages, modals, questionnaire d'intro).
- Persistance atomique JSON compatible avec les fichiers `data/` existants (`buttons.json`, `persistent-buttons.json`, `menus.json`, `persistent-menus.json`, `polls.json`, etc.).
- Journalisation rotative quotidienne dans `logs/` sans jamais exposer le jeton Discord ni les jetons d'interaction.

## Compilation

```powershell
# Version optimisée (recommandée pour l'exploitation)
cargo build --release

# Tests unitaires
cargo test
```

Le binaire est produit dans `target\release\discord-mcp.exe`.

## Configuration

Copier `.env.example` en `.env` (ignoré par git) ou passer `--env-file CHEMIN` (par exemple le `.env` existant de la version Node) :

```powershell
.\target\release\discord-mcp.exe --env-file "C:\Users\Deamon\Desktop\Backup\Serveur MCP\serveur_discord\.env"
```

Variables principales :

| Variable | Défaut | Rôle |
| --- | --- | --- |
| `DISCORD_BOT_TOKEN` / `DISCORD_TOKEN` | — | Jeton du bot Discord (obligatoire pour les appels API / passerelle) |
| `FASTMCP_HOST` | `localhost` | Interface d'écoute (`localhost` écoute sur `127.0.0.1` et `[::1]`) |
| `FASTMCP_PORT` | `3141` | Port HTTP MCP |
| `FASTMCP_ENDPOINT` | `/mcp` | Route MCP |
| `DISCORD_MCP_HOME` | dossier courant | Racine des dossiers `data/`, `logs/`, `cache/` et `discord-status.json` |
| `DISCORD_GATEWAY` | `on` | `off` / `0` / `false` pour désactiver la passerelle WebSocket |
| `FIXUP_X_LINKS` | `on` | Envoie les liens de posts `x.com` / `twitter.com` en `fixupx.com` (`off` pour les laisser ; écart voulu avec Node) |
| `ADMIN_USER_ID` | — | Identifiant administrateur |
| `SENTINEL_CHANNEL_ID` | `1460428956518846466` | Canal Sentinel par défaut |
| `LOG_LEVEL` | `info` | Niveau de log (`error`, `warn`, `info`, `debug`, `trace`) |

## Lancement

### Manuel

```powershell
.\start_server.ps1
# Ou sur un port spécifique :
.\start_server.ps1 -Port 3149
# Port en ligne de commande avec le binaire seul (prime sur FASTMCP_PORT) :
.\target\release\discord-mcp.exe --port 3210
# Ou avec un fichier .env explicite :
.\start_server.ps1 -EnvFile "C:\chemin\vers\.env"
```

### Depuis MCP Control

La Boutique de [MCP Control](https://github.com/DeamonDev888/mcp-control) installe le binaire de la dernière
release (port 3210 et suivants). Renseigner `DISCORD_TOKEN` à l'installation. Si un autre serveur utilise déjà
le même bot, mettre `DISCORD_GATEWAY=off` sur l'un des deux pour éviter que les boutons et menus soient traités
deux fois.

### Au démarrage de Windows

Le script `install_startup.ps1` enregistre une tâche planifiée Windows (au logon utilisateur, sans fenêtre console visible) :

```powershell
# Installer la tâche de démarrage
.\install_startup.ps1

# Supprimer la tâche de démarrage
.\install_startup.ps1 -Uninstall
```

## Les 25 outils MCP (`discord_*`)

- **Serveur & administration (3)** :
  - `discord_servers` (`lister`, `info`, `statut`, `reinitialiser`)
  - `discord_audit_log` (journal d'audit filtrable)
  - `discord_events` (`lister`, `creer`, `modifier`, `supprimer`)
- **Canaux & catégories (3)** :
  - `discord_channels` (`lister`, `info`, `creer`, `modifier`, `supprimer`)
  - `discord_channel_permissions` (`lister`, `definir`, `supprimer`)
  - `discord_categories` (`lister`, `trouver`, `creer`, `modifier`, `supprimer`)
- **Messages & réactions (5)** :
  - `discord_send_message` (canal, DM `userId`, réponse `replyToMessageId`, transfert `forward*`)
  - `discord_read_messages` (historique avec pagination `before`/`after`, message précis, épinglés `pinned`, résolution profonde `url`/`resolve`)
  - `discord_manage_message` (`modifier`, `supprimer`, `supprimer_masse`, `epingler`, `desepingler`)
  - `discord_reactions` (`ajouter`, `ajouter_plusieurs`, `retirer`, `vider`, `lister`)
  - `discord_code_preview` (coloration syntaxique + découpage UTF-16)
- **Embeds & médias (3)** :
  - `discord_embed_create` (embeds riches, `lite: true`, 24 thèmes, SVG→PNG `resvg`, boutons/menus, auto-update)
  - `discord_embed_manage` (`lister`, `details`, `modifier`, `themes`)
  - `discord_list_images` (1 630 logos + 531 images thématiques + Unsplash/Picsum)
- **Forums & threads (2)** :
  - `discord_forums` (`lister_forums`, `lister_posts`, `creer_post`, `lire_post`, `repondre_post`, `supprimer_post`, `tags`)
  - `discord_threads` (`lister`, `creer`, `modifier`, `supprimer`, `rejoindre`, `quitter`)
- **Webhooks (1)** :
  - `discord_webhooks` (`lister`, `creer`, `envoyer`, `modifier`, `supprimer` — sans jamais exposer le token)
- **Fichiers (2)** :
  - `discord_upload_file`, `discord_download_file`
- **Membres, modération & rôles (3)** :
  - `discord_members` (`lister`, `rechercher`, `info`, `surnom`, `deplacer`)
  - `discord_moderation` (`expulser`, `bannir`, `debannir`, `lister_bans`, `exclure`, `retirer_exclusion`, `avertir`)
  - `discord_roles` (`lister`, `creer`, `modifier`, `supprimer`, `attribuer`, `retirer`, `permissions`)
- **Composants interactifs (3)** :
  - `discord_polls`, `discord_buttons`, `discord_menus`

## Données migrées (`data/`)

Les fichiers de persistance existants (`buttons.json`, `buttons.json.bak`, `persistent-buttons.json`) sont repris tels quels dans `data/` et sauvegardés automatiquement avant chaque écriture (`.bak` + remplacement atomique `.tmp`).
