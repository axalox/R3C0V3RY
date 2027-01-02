<p align="center"><img src="assets/icon.png" width="128" alt="Icône de R3C0V3RY : un chien sauveteur tenant un document"></p>

# R3C0V3RY

Récupération de fichiers supprimés sur un volume Windows ou Linux,
en Rust avec GPUI.

## Systèmes pris en charge

Les fichiers prêts à l'emploi sont sur la
[page des releases](https://github.com/axalox/R3C0V3RY/releases/latest).

### Windows 10 et 11

| Architecture | Fichier | Essais |
| --- | --- | --- |
| 64 bits (x64) | `R3C0V3RY-x64.exe` | développé et essayé sous Windows 11 |
| ARM64 | `R3C0V3RY-arm64.exe` | tests automatiques passés sur une ancienne version dans une machine virtuelle Windows 11 ; fenêtre non essayée |
| 32 bits (x86) | `R3C0V3RY-x86.exe` | compilé, non essayé |

Windows 10 n'a pas été essayé. Windows 7, 8 et 8.1 ne sont pas pris en charge.

### Linux (x86_64 et ARM64)

| Distribution | Essais de la fenêtre (version 0.6.0) |
| --- | --- |
| Ubuntu 22.04 LTS | installation et démarrage, dans un conteneur |
| Ubuntu 24.04 LTS | installation et démarrage, dans un conteneur ; analyse, aperçus et restauration sous GNOME en machine virtuelle |
| Ubuntu 26.04 LTS | installation et démarrage, dans un conteneur |
| Ubuntu 26.10 | installation et démarrage, dans un conteneur |

Il faut la glibc 2.35 ou plus récente et un pilote Vulkan (`mesa-vulkan-drivers` sous
Ubuntu). Les autres distributions n'ont pas été essayées ; le paquet `.deb` est prévu pour
Ubuntu. Il n'y a pas de version Linux 32 bits, et pas de version macOS.

Le tableau porte sur x86_64. La version ARM64 n'a été essayée qu'en émulation, sans matériel
ARM64 : paquets installés sur les quatre versions d'Ubuntu, tests automatiques passés sous
22.04, fenêtre, analyse et aperçu d'une image sur le bureau Ubuntu 26.04 (session live).
La restauration depuis la fenêtre et la demande de mot de passe n'y ont pas été essayées.

Les machines virtuelles et conteneurs ne remplacent pas un essai sur du matériel : sous
Linux, ni disque physique ni vraie carte graphique n'ont été essayés.

## Lancer

Depuis les sources :

```
cargo run --release
```

Lire un disque exige les droits administrateur : au premier refus, le bouton
« Relancer en administrateur » apparaît. Le programme relancé reprend vos choix et
l'analyse.

## Linux (Ubuntu 22.04 et suivantes)

Installer le paquet : `sudo apt install ./R3C0V3RY-amd64.deb` (`-arm64.deb` sur ARM64), ou lancer le binaire de
l'archive `.tar.gz` (voir `LISEZ-MOI.txt`).

Les fonctions sont les mêmes que sous Windows, avec ces différences :

- les disques portent leur nom Linux (`sda2`, `nvme0n1p3`, volumes LVM et LUKS déverrouillés) ;
- lire un disque demande le mot de passe, au bouton « Lire en administrateur ». La fenêtre
  reste ouverte et ne tourne jamais en administrateur : un assistant lancé par `pkexec` ouvre
  les disques en lecture seule ;
- la restauration est refusée vers tout dossier qui repose sur les secteurs analysés, ou dont
  on ne sait pas sur quoi il repose (partage réseau, `tmpfs`, système superposé) ;
- les PDF sont rendus par [hayro](https://github.com/LaurenzV/hayro), le son et la vidéo par
  GStreamer (`gstreamer1.0-libav` ajoute les codecs courants) ;
- la destruction annonce « d'anciens blocs ont pu subsister » sur btrfs, ZFS, XFS et les
  autres systèmes qui n'écrasent pas sur place ;
- installée par le paquet, l'application se met à jour par `apt` ; depuis l'archive, elle
  remplace son propre binaire.

Compiler et construire les paquets, sur Ubuntu 22.04 pour que le binaire marche aussi sur les
versions suivantes : `sh tools/linux/paquet.sh`. Paquets de compilation : `build-essential
clang cmake pkg-config libasound2-dev libfontconfig-dev libfreetype-dev libssl-dev
libzstd-dev libwayland-dev libx11-xcb-dev libxkbcommon-x11-dev libxcb1-dev
libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev`.

Depuis une machine x86_64, `ARCH=arm64 sh tools/linux/paquet.sh` compile pour ARM64 ; il faut
le compilateur croisé (`crossbuild-essential-arm64`), les bibliothèques `:arm64` et la cible
Rust `aarch64-unknown-linux-gnu`.

## Dans le terminal

`r3c0v3ry-tui` offre les mêmes fonctions en plein écran dans un terminal, sous Windows et
Linux, sans bureau ni pilote graphique : utile sur un serveur, par SSH ou depuis un système de
secours. La touche `?` affiche les commandes.

```
cargo run --release --no-default-features --features tui --bin r3c0v3ry-tui
```

- Les fichiers `.r3c` sont les mêmes que ceux de la fenêtre.
- L'aperçu dessine les images, pages PDF et vignettes en blocs de couleur, à faible
  résolution.
- Les chemins se saisissent au clavier (`Tab` complète le nom).
- Sous Linux, la fonction `media` ajoute son et vidéo par GStreamer (`--features tui,media`) ;
  le paquet `r3c0v3ry-tui` l'inclut, le binaire seul non.
- Lire un disque : touche `g` (UAC sous Windows, `pkexec` sous Linux).

Dans les releases : `R3C0V3RY-tui-x64.exe`, `-x86` et `-arm64` pour Windows ;
`R3C0V3RY-tui-amd64.deb` et `-arm64`, ou `R3C0V3RY-tui-linux-x86_64.tar.gz` et `-aarch64`,
pour Linux.

Sous Linux, elle a été essayée au clavier sous WSL. Sous Windows, son parcours complet n'a pas
encore été essayé, et la saisie du mot de passe `pkexec` depuis le terminal non plus.

## Utiliser

1. Choisir un lecteur, puis **Analyser**. Activer au besoin **Analyse approfondie**
   (signatures), plus longue.
2. Filtrer par nom ou dossier, cocher les fichiers. Les colonnes se redimensionnent en tirant
   leurs bordures dans les en-têtes, et la liste a une barre de défilement.
3. **Restaurer** vers un dossier situé sur un **autre** disque. Un rapport
   `rapport-restauration.csv` y liste les fichiers réussis et échoués (avec la raison).

Les boutons **Type**, **Date** et **Taille** restreignent la liste ; un clic passe au choix
suivant. Un fichier sans date connue est écarté dès qu'un filtre de date est actif.

**Enregistrer l'analyse** écrit la liste dans un fichier `.r3c`, sur un autre disque que celui
analysé ; **Ouvrir une analyse** la reprend sans analyser de nouveau. La restauration n'est
acceptée que si le volume a le même numéro de série et la même taille. Le disque a pu changer
entre-temps : vérifiez les fichiers. Le `.r3c` contient les noms des fichiers et le contenu des
très petits : ne le partagez pas à la légère.

**Aperçu** ouvre un panneau : cliquer une ligne montre le fichier, la case le coche.

| Fichiers | Ce qui est montré |
| --- | --- |
| jpg, png, gif, bmp, webp (32 Mio au plus) | l'image (première image d'un gif) |
| txt, md, csv, log, json, xml, html, code source… | le début du texte |
| pdf (64 Mio au plus) | la première page |
| docx, docm, dotx, dotm, xlsx, xlsm, pptx, pptm, ppsx, potx, odt, ods, odp | le texte sans mise en page ; une seule feuille d'un xlsx |
| ott, ots, otp, fodt, fods, fodp, fodg, sxw, sxc, sxi, abw, zabw, rtf | le texte |
| epub, fb2, fbz, fb2.zip, mobi, azw, azw3, prc (sans DRM) | le début du livre |
| cbz | la première page |
| xcf (GIMP) | l'image composée de ses calques |
| sla, scd, sla.gz (Scribus) | le texte, page par page, sans la mise en page |
| pcraft, vectorcraft, drawcraft, designcraft, figcraft, sc, fcproj (ArtCraft) | l'image que le logiciel a enregistrée dans le fichier ; à défaut, pour les quatre derniers et s'ils en ont, le texte ou le plan |
| deckcraft (DeckCraft) | le texte, diapositive par diapositive |
| ecproj, scraft, scraftz, anicraft, tcraft (ArtCraft) | le plan : compositions, pistes, scènes, calques |
| mcraft, mcmat, sbs (MaterialCraft) | les graphes et leurs paramètres |
| scjson (GridCraft), dxf (CADCraft) | les cellules ; les textes du dessin |
| catalog.snap (LightCraft), stencilcraft | les albums et les chemins des photos ; les calques et textes |
| blend, blend1… (Blender) | la vignette enregistrée avec le fichier ; à défaut, les noms des scènes, objets et matériaux |
| stl, obj, ply, glb, gltf, 3mf | le modèle dessiné en volume, sans matériaux ni textures (gltf : seulement s'il contient ses données) |
| fbx (binaire) | les noms des objets |
| svg | le dessin (images liées à d'autres fichiers ignorées) |
| kra, ora, odg, FCStd | l'image enregistrée dans le fichier par le logiciel |
| tex, bib, rst, org, adoc, po, diff, patch | le début du texte |
| mp4, mov, m4v, 3gp, avi, wmv, mkv, webm | une image, les dimensions et la durée |
| mp3, wav, m4a, aac, flac, wma, ogg (128 Mio au plus) | la durée et un bouton Lire / Pause |

Pas d'aperçu pour doc, xls, ppt, xlsb, dwg, cbr, djvu, kfx, max, 3ds, c4d, mb,
skp, usd, les livres protégés
par DRM ni les MOBI compressés en HUFF/CDIC. L'image enregistrée par un logiciel
peut être petite ou en retard sur le dernier état du document. Les modes de fusion rares et les effets de calque de GIMP sont approximés (le panneau
l'indique) ; un xcf compressé (xcf.gz, xcf.bz2) n'est pas lu. Dans un RTF, les pages de codes par police et les
alphabets asiatiques ne sont pas décodés. Sous Windows, PDF, vidéos et sons sont
décodés par le système : un codec absent donne un message. La lecture se fait en mémoire,
le contenu n'est écrit sur aucun disque.

Dès qu'un fichier est perdu, évitez d'écrire sur son disque : n'y installez rien
et, si possible, compilez R3C0V3RY avant la perte ou lancez-le depuis un autre disque.

## Mises à jour

Au démarrage, R3C0V3RY demande à GitHub s'il existe une version plus récente, sans rien écrire
sur le disque (`R3C0V3RY_NO_MAJ=1` coupe cette vérification). Rien n'est téléchargé sans deux
clics sur le bouton en bas à droite : le premier rappelle sur quel disque la mise à jour écrira.
L'exécutable n'est installé que si son empreinte figure dans un manifeste signé ; l'application
redémarre ensuite, et revient à l'ancienne version si la nouvelle ne démarre pas.

Les versions jusqu'à la 0.4.0 ne savent pas se mettre à jour.

Publication : compiler les exécutables Windows de `release/` et y copier les fichiers
produits par `tools/linux/paquet.sh`, puis
`python tools/signer_publication.py signer --cle CHEMIN.pem --version N.N.N` et joindre à la
release GitHub les six exécutables (fenêtre et terminal), les binaires Linux, les `.deb`, les
archives `.tar.gz`,
`R3C0V3RY.manifeste` et `R3C0V3RY.manifeste.sig`.

## Détruire définitivement

- **Ajouter des fichiers à détruire** : fichiers encore présents, écrasés puis supprimés.

Rien n'est détruit avant la fermeture, qui demande de taper `DETRUIRE`. Limites : sur SSD
ou clé USB l'effacement physique n'est pas garanti ; des copies peuvent subsister
(OneDrive, points de restauration, journaux du disque). En NTFS, le **nom** d'un fichier
détruit peut rester lisible dans les structures du disque.

Les fichiers **déjà** supprimés ne sont pas effacés par cette application.

## Formats

| Format | Niveau | Essayé sur une image réelle |
|---|---|---|
| NTFS | noms et contenu | oui |
| exFAT, FAT32 | noms et contenu | non (images fabriquées par les tests) |
| FAT12, FAT16 | noms et contenu | oui |
| ext3, ext4 | noms et contenu, d'après le journal | oui |
| ext2 | la suppression efface tout : signatures (analyse approfondie) | oui, rien sans signatures |
| Btrfs | signatures seulement | oui |
| XFS, APFS, F2FS, HFS+, JFS, ReiserFS, NILFS2 | signatures seulement | non |
| LUKS, BitLocker (verrouillé), LVM, ZFS | refusés | non |

« Signatures seulement » : ni noms ni dossiers, un volume APFS ou HFS+ chiffré ne donne rien,
les fichiers encore présents apparaissent aussi, et les fichiers compressés ou rangés dans les métadonnées restent introuvables.

Les partitions sans lettre (Linux, Mac) sont listées sous « Disque N · partition M ».
**Si Windows propose de formater un tel disque, refusez.**

## Partitions effacées

Pour une partition supprimée de la table (Gestion des disques, `diskpart clean`…) :

1. Sur la ligne « Partitions effacées », choisir le disque, puis « Analyser ». Le
   disque est lu en entier hors des partitions actuelles : comptez des heures sur
   un grand disque. « Annuler » garde ce qui a été trouvé.
2. Choisir une ligne de « Partitions retrouvées », puis « Analyser ». Tous les
   fichiers sont listés, ceux qui n'étaient pas supprimés compris.
3. Restaurer sur un **autre** disque : les dossiers sont recréés. Si une partition
   actuelle recouvre la partition retrouvée, ses fichiers sont notés « Incertain ».

- Systèmes reconnus : NTFS, FAT12/16/32, exFAT et ext. Un volume BitLocker est
  signalé mais reste illisible.
- Si le premier secteur est perdu, la copie de secours de NTFS, FAT32 et exFAT
  est utilisée ; pour ext, non.
- « Analyse approfondie » fouille tout le disque, intérieur des partitions comprises, pour
  une ancienne partition recouverte en partie par une nouvelle.
- La table des partitions n'est ni réparée ni modifiée.
- Ce n'est pas un formatage : voir ci-dessous.

## Après un formatage

Lancer une **Analyse approfondie** sur le volume formaté. Les enregistrements de l'ancien
NTFS qui subsistent dans l'espace libre rendent noms et dossiers, sous
`(avant formatage)`, notés « Incertain » ; le reste est cherché par signatures.

Essayé sur des images formatées sous Linux (vers NTFS et exFAT), **pas** sur un volume
formaté par Windows. Un formatage **complet** de Windows (case « formatage rapide » décochée)
écrit des zéros partout : il ne reste rien. Sur un SSD, TRIM efface en général le contenu.

## États

| État     | Signification                                            |
|----------|----------------------------------------------------------|
| Bon      | Les clusters du fichier sont libres, ou le fichier était encore présent (partition retrouvée) |
| Partiel  | Une partie des clusters a été réattribuée                |
| Incertain | Emplacement supposé : ouvrez le fichier pour le vérifier     |
| Écrasé   | Tous les clusters ont été réattribués (non restaurable)  |
| Non géré | Emplacement illisible ; en NTFS, fichier compressé, chiffré (EFS) ou dont une partie de la description est perdue |

« Bon » n'est pas une garantie : un SSD avec TRIM efface souvent le contenu, et un
cluster a pu être réutilisé puis libéré. Vérifiez chaque fichier restauré.

## Signatures

L'analyse approfondie cherche, dans l'espace libre seulement, les débuts de fichiers
JPEG, PNG, GIF, WAV, AVI, WebP, MP4/MOV/HEIC, ZIP (dont docx, xlsx, pptx), PDF,
7z, RAR, MP3, FLAC, MKV/WebM, SQLite, anciens documents Office (doc, xls, ppt, msg),
Photoshop (psd), Blender non compressé et GIMP (xcf).
Elle ne retrouve ni le nom ni le dossier (`recupere_<position>.<ext>`), et
seulement les fichiers d'un seul tenant. Annuler garde ce qui a déjà été trouvé.

## Limites

- **FAT32** : la suppression efface la liste des clusters ; un fichier est supposé
  d'un seul tenant. Au-delà d'environ 65 000 clusters, Windows efface aussi une
  partie de l'adresse de départ : elle est devinée. Sans nom long, la première
  lettre du nom est perdue (remplacée par `_`) et les accents peuvent être faux.
- **exFAT** : fiable pour les fichiers d'un seul tenant, supposé pour les autres.
- **NTFS** : un fichier très fragmenté, décrit sur plusieurs enregistrements, est
  reconstitué s'ils sont tous encore là ; à la suppression, ils sont souvent vidés. Si seul
  son nom est perdu, il est listé sous `sans_nom_<numéro>`.
  D'une MFT très fragmentée, seule la première partie est lue
  (« ANALYSE PARTIELLE ») ; les flux alternatifs (ADS) ne sont pas restaurés.
- **ext3/4** : le journal est limité ; après beaucoup d'activité, les anciennes copies
  sont écrasées. Disposition « meta_bg » et données « inline » non gérées.
- **APFS** : pas de lecture des métadonnées.

## Essai sans risque

Sur une clé USB de test (NTFS, FAT32 ou exFAT) : copier quelques fichiers, les supprimer
avec Maj+Suppr, l'éjecter puis la rebrancher, l'analyser et restaurer vers `C:`.
Comparer ensuite avec les originaux.
