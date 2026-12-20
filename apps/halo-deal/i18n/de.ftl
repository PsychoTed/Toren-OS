# status: machine-translated
halo-deal-title = Halo Deal
new = Neu
restart = Neustart
undo = Zurück
auto = Vollenden
help = Hilfe
back = Schließen
send = Auf Zielstapel
mode = Ziehe { $n }
stats = Züge { $moves }   /   { $s } s
won = Gewonnen!
stock = Vorrat ({ $n })
waste = Ablage ({ $n })
column = Spalte { $p } ({ $n }) leer
column-0 = { $rank ->
    [ace] Spalte { $p } ({ $n }) oben Pik Ass
    [jack] Spalte { $p } ({ $n }) oben Pik Bube
    [queen] Spalte { $p } ({ $n }) oben Pik Dame
    [king] Spalte { $p } ({ $n }) oben Pik König
   *[number] Spalte { $p } ({ $n }) oben Pik { $number }
    }
column-1 = { $rank ->
    [ace] Spalte { $p } ({ $n }) oben Herz Ass
    [jack] Spalte { $p } ({ $n }) oben Herz Bube
    [queen] Spalte { $p } ({ $n }) oben Herz Dame
    [king] Spalte { $p } ({ $n }) oben Herz König
   *[number] Spalte { $p } ({ $n }) oben Herz { $number }
    }
column-2 = { $rank ->
    [ace] Spalte { $p } ({ $n }) oben Kreuz Ass
    [jack] Spalte { $p } ({ $n }) oben Kreuz Bube
    [queen] Spalte { $p } ({ $n }) oben Kreuz Dame
    [king] Spalte { $p } ({ $n }) oben Kreuz König
   *[number] Spalte { $p } ({ $n }) oben Kreuz { $number }
    }
column-3 = { $rank ->
    [ace] Spalte { $p } ({ $n }) oben Karo Ass
    [jack] Spalte { $p } ({ $n }) oben Karo Bube
    [queen] Spalte { $p } ({ $n }) oben Karo Dame
    [king] Spalte { $p } ({ $n }) oben Karo König
   *[number] Spalte { $p } ({ $n }) oben Karo { $number }
    }
home = Zielstapel { $p } ({ $n })
hidden = Verdeckt
keys = Tab, Pfeile: Fokus   Enter: nehmen / legen   Esc: abbrechen
actions = D ziehen / wenden   U zurück   N neu   R Neustart   H Hilfe
more = F oder Klick: Ziel   A: vollenden   Menü oder Rechtsklick: Optionen
rules = Absteigend mit Farbwechsel ziehen. König auf leere Plätze.
goal = Je Farbe von Ass bis König. M wechselt den Ziehmodus.
face-0 = { $rank ->
    [ace] Pik Ass, offen
    [jack] Pik Bube, offen
    [queen] Pik Dame, offen
    [king] Pik König, offen
   *[number] Pik { $number }, offen
    }
face-1 = { $rank ->
    [ace] Herz Ass, offen
    [jack] Herz Bube, offen
    [queen] Herz Dame, offen
    [king] Herz König, offen
   *[number] Herz { $number }, offen
    }
face-2 = { $rank ->
    [ace] Kreuz Ass, offen
    [jack] Kreuz Bube, offen
    [queen] Kreuz Dame, offen
    [king] Kreuz König, offen
   *[number] Kreuz { $number }, offen
    }
face-3 = { $rank ->
    [ace] Karo Ass, offen
    [jack] Karo Bube, offen
    [queen] Karo Dame, offen
    [king] Karo König, offen
   *[number] Karo { $number }, offen
    }
jump = 1–7 Spalten   J/K Karten   W Ablage   I Vorrat   L Ziele
rank = { $rank ->
    [ace] A
    [jack] B
    [queen] D
    [king] K
   *[number] { $number }
    }
