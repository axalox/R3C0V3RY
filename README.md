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
