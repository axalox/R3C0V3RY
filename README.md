# R3C0V3RY

Récupération de fichiers supprimés sur un volume NTFS, FAT32 ou exFAT (Windows),
en Rust avec GPUI.

## Lancer

```
cargo run --release
```

Lire un disque exige les droits administrateur : au premier refus, le bouton
« Relancer en administrateur » apparaît.

## Utiliser

1. Choisir un lecteur, puis **Analyser**. Activer au besoin **Analyse approfondie**
   (signatures), plus longue.
2. Filtrer par nom ou dossier, cocher les fichiers.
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
- FAT12, FAT16, ext4 et APFS ne sont pas gérés.

## Essai sans risque

Sur une clé USB de test (NTFS, FAT32 ou exFAT) : copier quelques fichiers, les supprimer
avec Maj+Suppr, l'éjecter puis la rebrancher, l'analyser et restaurer vers `C:`.
Comparer ensuite avec les originaux.
