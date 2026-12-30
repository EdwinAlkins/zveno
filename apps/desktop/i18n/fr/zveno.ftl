# Interface de Zveno en français. Mêmes identifiants et variables que en/zveno.ftl.

## Settings page

settings-tab-general = Général
settings-tab-assistant = Assistant IA
settings-tab-calendar = Agenda
settings-tab-privacy = Confidentialité
settings-language = Langue de l’application
settings-language-help = Pour l’interface et les réponses de l’IA. Vos notes existantes ne sont pas traduites. La langue parlée en réunion se choisit dans Audio.
system-default = Système
settings = Réglages

## Appearance

appearance = Apparence
appearance-help = « Système » suit le mode clair ou sombre de votre bureau.
appearance-light = Clair
appearance-dark = Sombre

## Start at login

autostart-title = Ouverture de session
autostart-help = Zveno attend dans la barre du haut et prévient avant les réunions. Rien n'est enregistré sans votre accord.
autostart-enable = Lancer Zveno à l'ouverture de session, fenêtre masquée
autostart-failed = Lancement automatique non modifié : { $error }

## Technical log

size-kilobytes = { $size } Ko
size-megabytes = { $size } Mo
log-title = Journal technique
log-help = Aide à comprendre un problème après coup. Il reste sur cet ordinateur, sans texte de réunion, de note ni de titre.
log-unavailable = Journal indisponible pour ce lancement.
log-detail = Niveau de détail
log-detail-not-saved = Niveau changé, mais non retenu.
log-export = Exporter le diagnostic
log-export-help = Archive zip : fichiers du journal et informations système
log-erase-confirm = Confirmer l’effacement
log-erased = Journal effacé.
log-erase-failed = Effacement incomplet, réessayez.
keep = Garder
log-erase = Tout effacer…
log-kept = { $size } · gardé { $days } jours, { $limit } au plus
log-exported = Créé : { $path }
log-export-failed = Diagnostic non créé : vérifiez l’espace libre du dossier Documents.

## Processor or graphics card

speed-estimate = Estimer le gain
speed-measuring = Mesure en cours, environ 30 s…
speed-failed = Mesure impossible : moteur indisponible.
decimal-separator = ,
speed-result = Processeur : { $cpu } s · carte graphique : { $gpu } s.
speed-gpu-faster = { $line } La carte graphique est environ { $times } fois plus rapide : activez-la.
speed-gpu-slower = { $line } Sur ce poste, la carte graphique n’accélère pas : gardez le processeur.
local-summaries = Synthèse locale
use-gpu = Utiliser la carte graphique (Vulkan)
speed-estimating = Estimation en cours…
gpu-engine-missing = Moteur Vulkan absent : voir le README pour le compiler.
speed-summary-help = Pose une même question fictive aux deux moteurs (environ 30 s).

## Suggestions during the meeting

live-suggestions-help = Décisions, actions et questions relevées. Rien n'est ajouté à la note sans votre accord.
live-title = Pendant la réunion
live-help = Zveno relève décisions, actions et questions au fil de la réunion, sur cet ordinateur. Vous les validez dans la relecture. Le processeur travaille davantage pendant l'enregistrement.
live-enable = Proposer décisions et actions en direct
live-suggestions = { $count ->
    [one] { $count } proposition
   *[other] { $count } propositions
} à relire

## External provider

provider-key-stored = Clé rangée dans le trousseau du système.
provider-title = Fournisseur externe
provider-help = Facultatif. Adresse, modèle et clé d'une API compatible OpenAI. Rien ne part sans la case de consentement ni sans confirmation de l'aperçu.
provider-refresh = Actualiser la consommation
provider-address = Adresse
provider-model = Modèle
provider-key = Clé
provider-key-in-keyring = rangée dans le trousseau
provider-store-key = Ranger la clé
provider-limit = Limite par mois
provider-limit-help = Repère : la synthèse d’une heure de réunion réserve 30 000 à 40 000 tokens.
provider-consent = Je suis conscient que mes données seront partagées avec le fournisseur choisi.
provider-limit-missing = Choisissez une limite. À zéro, rien n’est envoyé.
provider-usage = Ce mois-ci · { $used } sur { $limit } tokens
provider-usage-help = Dont { $reserved } réservés et { $uncertain } incertains. Remis à zéro le 1er du mois (UTC). Estimation : la facture du fournisseur fait foi.
provider-incomplete = Adresse HTTPS et modèle requis.
provider-save = Enregistrer les réglages

## AI agents

agents-paste-command = 1. Collez cette commande dans un terminal.
agents-claude-code-open = 2. Ouvrez Claude Code.
agents-check = 3. Tapez /mcp : « zveno » doit apparaître.
agents-claude-paste = 1. Dans Claude, ouvrez Settings → Developer → Edit Config, puis collez ce texte dans claude_desktop_config.json.
agents-claude-merge = Fichier déjà rempli ? Ajoutez seulement « zveno » dans « mcpServers », sans effacer le reste.
agents-claude-restart = 2. Quittez complètement Claude, puis rouvrez-le.
agents-codex-open = 2. Ouvrez une nouvelle session Codex.
agents-hermes-tools = 2. Gardez les quatre outils proposés.
agents-hermes-open = 3. Ouvrez une nouvelle session Hermes.
agents-title = Agents IA
agents-help = Un agent comme Claude, Codex ou Hermes peut chercher et lire toutes vos notes, vos comptes rendus et vos verbatims, sans rien modifier. Ce qu'il lit peut être envoyé à son fournisseur. Vous pouvez couper l'accès à tout moment.
agents-enable = Activer le MCP (notes et verbatim)
agents-set-up = Installer dans un agent…
agents-set-up-title = Installer dans un agent
close = Fermer
copied = Copié
copy = Copier
agents-try = Essayez : « Résume ma dernière réunion dans Zveno. »

## Telling the participants

consent-message = Pour info : je prends des notes de cette réunion avec un outil qui transcrit sur mon ordinateur. Dites-le-moi si vous préférez que je l'arrête.
consent-now = Prévenez les participants
consent-copy = Copier le message
consent-stop-reminding = Ne plus rappeler
consent-title = Prévenir les participants
consent-help = Au démarrage d'une capture, Zveno rappelle d'informer les participants et propose ce message à copier dans le chat de la visio. Il n'envoie rien lui-même.
consent-remind = Rappeler au démarrage d'une capture

## Audio devices

devices-unavailable = Périphériques indisponibles. Vérifiez le service audio et pactl, puis actualisez.
devices-title = Appareils audio
devices-help = Testez un appareil à la fois. Seul le niveau sonore est affiché, sans enregistrement ni transcription.
refresh = Actualiser
devices-recording = Terminez la capture en cours avant de tester un appareil.
devices-looking = Recherche des périphériques…
devices-outputs = Haut-parleurs et casques
devices-outputs-help = La jauge mesure le son de toutes les applications sur cette sortie. Pour l’écouter, baissez le volume puis choisissez « Jouer un son ».
devices-no-output = Aucune sortie avec moniteur disponible.
devices-no-microphone = Aucun microphone disponible.
devices-hide-unplugged = Masquer les appareils non branchés
devices-default = Par défaut  ·{"  "}
devices-input = Entrée
devices-output = Sortie
devices-route = { $prefix }{ $route }  ·  n° { $index }
stop = Arrêter
devices-test = Tester
devices-connecting = Connexion…
devices-playing = Lecture…
devices-play = Jouer un son
devices-waiting = En attente du signal…
devices-speak = Parlez pour vérifier le niveau.
devices-live-output = Niveau de la sortie en direct
devices-show-unplugged = { $count ->
    [one] Afficher { $count } appareil non branché
   *[other] Afficher { $count } appareils non branchés
}

## Calendar

calendar-tomorrow = demain{" "}
calendar-error-link = Lien absent ou non HTTPS.
calendar-error-fetch = Agenda injoignable pour l’instant. Nouvel essai dans 10 min.
calendar-error-refused = Google refuse ce lien. Collez l’adresse secrète (…/private-…/basic.ics), pas l’adresse publique.
calendar-error-too-large = Agenda trop volumineux (8 Mio au plus). Importez plutôt un export.
calendar-error-format = Le lien ne renvoie pas un agenda iCal.
calendar-upcoming = Prochaines réunions
calendar-prepare = Préparer la note de cette réunion
calendar-title = Agenda
calendar-help = Collez l’« adresse secrète au format iCal » de Google Agenda (Paramètres de l’agenda → Intégrer l’agenda). Zveno la lit en lecture seule et vous prévient 2 minutes avant chaque réunion.
calendar-import-title = Ou importer un export
calendar-import-help = Si votre organisation désactive l’adresse secrète : Google Agenda → Paramètres → Importer et exporter → Exporter, puis choisissez l’archive .zip téléchargée. Zveno en garde une copie privée. Réimportez de temps en temps pour voir les nouvelles réunions : celles d’avant le début du nouvel export sont conservées, jusqu’à ce que vous retiriez l’export.
calendar-none = Aucun agenda branché.
calendar-soon = { $soon ->
    [one] { $soon } réunion
   *[other] { $soon } réunions
} dans les prochaines 36 h
calendar-status-link = Lien iCal · { $count }.
calendar-status-imported-today = Export importé aujourd’hui · { $count }.
calendar-status-imported = Export importé il y a { $days } j · { $count }.
calendar-status-imported-old = Export importé il y a { $days } j · { $count }. Réimportez pour voir les nouvelles réunions.
calendar-note-title = Notes de réunion
calendar-note-help = La date, l’heure et les participants sont copiés en haut de la note préparée depuis l’agenda. Ils restent sur ce poste : ni la synthèse ni les questions ne lisent ce texte.
calendar-add-participants = Ajouter les participants à la note
calendar-link-stored = Un lien est rangé dans le trousseau.
calendar-link-remove = Supprimer le lien
calendar-import-used = {" "}L’export importé est utilisé à la place.
calendar-link-store = Ranger le lien
calendar-imported = Export importé · { $count ->
    [one] { $count } réunion
   *[other] { $count } réunions
} dans les 36 h
calendar-imported-kept = {" "}· { $count ->
    [one] { $count } réunion passée conservée
   *[other] { $count } réunions passées conservées
}
calendar-import-choosing = Choix du fichier…
calendar-import = Importer un export…
calendar-import-remove = Retirer l’export
calendar-import-remove-failed = Copie de l’agenda impossible à retirer.

## Models on this computer

model-processor-too-old = Le processeur de cet ordinateur est trop ancien pour les moteurs locaux (AVX2 requis).
model-install = Installer le modèle { $name }
model-install-help = { $size } à télécharger une fois depuis Hugging Face (licence { $license }).
model-verifying = Vérification de l’empreinte…
model-downloading-left = { $done } sur { $total } · environ { $minutes } min restantes
model-downloading = { $done } sur { $total }
model-pause = Mettre en pause
model-resume = Reprendre le téléchargement
model-download = Télécharger le modèle
model-change = Changer…
model-summary-ready = Modèle installé : la synthèse locale est prête.
model-not-gguf = Ce fichier n’est pas un modèle GGUF.
model-choose-summary = Choisir un modèle de synthèse
model-gguf-files = Modèle GGUF (.gguf)
model-transcription-ready = Modèle installé : la transcription est prête pour la prochaine capture.
model-not-whisper = Ce fichier n’est pas un modèle Whisper (ggml).
model-file = Modèle : { $name }
model-transcription-engine-missing = Moteur de transcription absent de cette installation. Réinstallez Zveno, ou compilez zveno-whisper (README).
model-transcription-help = Ensuite, vos réunions sont transcrites sur cet ordinateur : le son ne part nulle part.
model-choose-bin = Choisir un fichier .bin…
model-choose-transcription = Choisir un modèle de transcription
model-whisper-files = Modèle Whisper (.bin)
model-file-origin = Modèle : { $name } · { $origin }
model-summary-engine-missing = Moteur de synthèse absent de cette installation. Réinstallez Zveno, ou compilez zveno-llama (README, « Synthèse locale sur le poste »).
model-summary-help = Ensuite, les synthèses, rattrapages et questions sont calculés sur cet ordinateur : rien ne part ailleurs.
model-choose-gguf = Choisir un fichier .gguf…

## Transcription settings

transcription-use-gpu = Accélérer la transcription avec Vulkan
transcription-spoken-language = Langue parlée
transcription-engine-missing-gpu = Le moteur zveno-whisper-vk manque à côté de zveno-whisper. La transcription reste disponible sur le processeur.
transcription-help = Ces choix s’appliquent aux prochains enregistrements.
transcription-title = Transcription locale
transcription-speed-help = Transcrit une même phrase fictive avec les deux moteurs (environ 30 s).
echo-title = Écho sans casque
echo-classic = Classique
echo-model = Petit modèle IA
echo-off = Aucun traitement
echo-help = Retire de votre micro la voix des participants qui sort des haut-parleurs. Le petit modèle IA garde mieux votre voix quand vous parlez en même temps, mais calcule davantage. « Aucun traitement » garde le son brut, pour comparer. Le choix vaut pour le prochain enregistrement. Tout reste sur cet ordinateur.

## Summary template

template-title = Gabarit de compte rendu
template-help = Gabarit proposé pour chaque nouvelle note. Pour une réunion récurrente de l'agenda, Zveno reprend le dernier gabarit choisi pour elle.
template-times = Écrire l’heure des passages cités dans le compte rendu
template-times-help = Pour les prochains comptes rendus. Les sources restent accessibles dans la relecture.
