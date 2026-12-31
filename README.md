<p align="center"><img src="assets/icon.png" width="128" alt="Icône de R3C0V3RY : un chien sauveteur tenant un document"></p>

# R3C0V3RY

Récupération de fichiers supprimés sur un volume Windows ou Linux,
en Rust avec GPUI.

## Lancer

```
cargo run --release
```

Lire un disque exige les droits administrateur : au premier refus, le bouton
« Relancer en administrateur » apparaît. Le programme relancé reprend vos choix et
l'analyse.

## Utiliser

1. Choisir un lecteur, puis **Analyser**. Activer au besoin **Analyse approfondie**
   (signatures), plus longue.
2. Filtrer par nom ou dossier, cocher les fichiers. Les colonnes se redimensionnent en tirant
   leurs bordures dans les en-têtes, et la liste a une barre de défilement.
3. **Restaurer** vers un dossier situé sur un **autre** disque.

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
alphabets asiatiques ne sont pas décodés. PDF, vidéos et sons sont
décodés par Windows : un codec absent donne un message. La lecture se fait en mémoire,
le contenu n'est écrit sur aucun disque.

Dès qu'un fichier est perdu, évitez d'écrire sur son disque : n'y installez rien
et, si possible, compilez R3C0V3RY avant la perte ou lancez-le depuis un autre disque.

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

## États

| État     | Signification                                            |
|----------|----------------------------------------------------------|
| Bon      | Les clusters du fichier sont encore libres               |
| Partiel  | Une partie des clusters a été réattribuée                |
| Incertain | Emplacement supposé : ouvrez le fichier pour le vérifier     |
| Écrasé   | Tous les clusters ont été réattribués (non restaurable)  |
| Non géré | Emplacement illisible ; en NTFS, fichier compressé, chiffré (EFS) ou décrit sur plusieurs enregistrements |

« Bon » n'est pas une garantie : un SSD avec TRIM efface souvent le contenu, et un
cluster a pu être réutilisé puis libéré. Vérifiez chaque fichier restauré.

## Signatures

L'analyse approfondie cherche, dans l'espace libre seulement, les débuts de fichiers
JPEG, PNG, GIF, WAV, AVI, WebP, MP4/MOV/HEIC, ZIP (dont docx, xlsx, pptx) et PDF.
Elle ne retrouve ni le nom ni le dossier (`recupere_<position>.<ext>`), et
seulement les fichiers d'un seul tenant. Annuler garde ce qui a déjà été trouvé.

## Limites

- **FAT32** : la suppression efface la liste des clusters ; un fichier est supposé
  d'un seul tenant. Au-delà d'environ 65 000 clusters, Windows efface aussi une
  partie de l'adresse de départ : elle est devinée. Sans nom long, la première
  lettre du nom est perdue (remplacée par `_`) et les accents peuvent être faux.
- **exFAT** : fiable pour les fichiers d'un seul tenant, supposé pour les autres.
- **NTFS** : d'une MFT très fragmentée, seule la première partie est lue
  (« ANALYSE PARTIELLE ») ; les flux alternatifs (ADS) ne sont pas restaurés.
- **ext3/4** : le journal est limité ; après beaucoup d'activité, les anciennes copies
  sont écrasées. Disposition « meta_bg » et données « inline » non gérées.
- **APFS** : pas de lecture des métadonnées.

## Essai sans risque

Sur une clé USB de test (NTFS, FAT32 ou exFAT) : copier quelques fichiers, les supprimer
avec Maj+Suppr, l'éjecter puis la rebrancher, l'analyser et restaurer vers `C:`.
Comparer ensuite avec les originaux.
