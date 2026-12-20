# status: machine-translated
halo-deal-title = Halo Deal
new = Nouveau
restart = Rejouer
undo = Annuler
auto = Finir
help = Aide
back = Retour
send = Vers la fondation
mode = Tirer { $n }
stats = Coups { $moves }   /   { $s } s
won = Gagné !
stock = Pioche ({ $n })
waste = Défausse ({ $n })
column = Colonne { $p } ({ $n }) vide
column-0 = { $rank ->
    [ace] Colonne { $p } ({ $n }) sommet as de pique
    [jack] Colonne { $p } ({ $n }) sommet valet de pique
    [queen] Colonne { $p } ({ $n }) sommet dame de pique
    [king] Colonne { $p } ({ $n }) sommet roi de pique
   *[number] Colonne { $p } ({ $n }) sommet { $number } de pique
    }
column-1 = { $rank ->
    [ace] Colonne { $p } ({ $n }) sommet as de cœur
    [jack] Colonne { $p } ({ $n }) sommet valet de cœur
    [queen] Colonne { $p } ({ $n }) sommet dame de cœur
    [king] Colonne { $p } ({ $n }) sommet roi de cœur
   *[number] Colonne { $p } ({ $n }) sommet { $number } de cœur
    }
column-2 = { $rank ->
    [ace] Colonne { $p } ({ $n }) sommet as de trèfle
    [jack] Colonne { $p } ({ $n }) sommet valet de trèfle
    [queen] Colonne { $p } ({ $n }) sommet dame de trèfle
    [king] Colonne { $p } ({ $n }) sommet roi de trèfle
   *[number] Colonne { $p } ({ $n }) sommet { $number } de trèfle
    }
column-3 = { $rank ->
    [ace] Colonne { $p } ({ $n }) sommet as de carreau
    [jack] Colonne { $p } ({ $n }) sommet valet de carreau
    [queen] Colonne { $p } ({ $n }) sommet dame de carreau
    [king] Colonne { $p } ({ $n }) sommet roi de carreau
   *[number] Colonne { $p } ({ $n }) sommet { $number } de carreau
    }
home = Fondation { $p } ({ $n })
hidden = Face cachée
keys = Tab, flèches : focus   Entrée : prendre / poser   Esc : fermer
actions = D tirer / retourner   U annuler   N nouveau   R rejouer   H aide
more = F ou clic : fondation   A : finir   Menu ou clic droit : options
rules = Alternez les couleurs en descendant. Roi sur une case vide.
goal = De l’as au roi par famille. M change la pioche.
face-0 = { $rank ->
    [ace] as de pique, face visible
    [jack] valet de pique, face visible
    [queen] dame de pique, face visible
    [king] roi de pique, face visible
   *[number] { $number } de pique, face visible
    }
face-1 = { $rank ->
    [ace] as de cœur, face visible
    [jack] valet de cœur, face visible
    [queen] dame de cœur, face visible
    [king] roi de cœur, face visible
   *[number] { $number } de cœur, face visible
    }
face-2 = { $rank ->
    [ace] as de trèfle, face visible
    [jack] valet de trèfle, face visible
    [queen] dame de trèfle, face visible
    [king] roi de trèfle, face visible
   *[number] { $number } de trèfle, face visible
    }
face-3 = { $rank ->
    [ace] as de carreau, face visible
    [jack] valet de carreau, face visible
    [queen] dame de carreau, face visible
    [king] roi de carreau, face visible
   *[number] { $number } de carreau, face visible
    }
jump = 1–7 colonnes   J/K cartes   W défausse   I pioche   L fondations
rank = { $rank ->
    [ace] A
    [jack] V
    [queen] D
    [king] R
   *[number] { $number }
    }
