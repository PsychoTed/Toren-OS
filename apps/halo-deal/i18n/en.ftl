halo-deal-title = Halo Deal
new = New
restart = Restart
undo = Undo
auto = Finish
help = Help
back = Back
send = Send to foundation
mode = Draw { $n }
stats = Moves { $moves }   /   { $s } s
won = You won!
stock = Stock ({ $n })
waste = Waste ({ $n })
column = Tableau { $p } ({ $n }) empty
column-0 = { $rank ->
    [ace] Tableau { $p } ({ $n }) top ace of spades
    [jack] Tableau { $p } ({ $n }) top jack of spades
    [queen] Tableau { $p } ({ $n }) top queen of spades
    [king] Tableau { $p } ({ $n }) top king of spades
   *[number] Tableau { $p } ({ $n }) top { $number } of spades
    }
column-1 = { $rank ->
    [ace] Tableau { $p } ({ $n }) top ace of hearts
    [jack] Tableau { $p } ({ $n }) top jack of hearts
    [queen] Tableau { $p } ({ $n }) top queen of hearts
    [king] Tableau { $p } ({ $n }) top king of hearts
   *[number] Tableau { $p } ({ $n }) top { $number } of hearts
    }
column-2 = { $rank ->
    [ace] Tableau { $p } ({ $n }) top ace of clubs
    [jack] Tableau { $p } ({ $n }) top jack of clubs
    [queen] Tableau { $p } ({ $n }) top queen of clubs
    [king] Tableau { $p } ({ $n }) top king of clubs
   *[number] Tableau { $p } ({ $n }) top { $number } of clubs
    }
column-3 = { $rank ->
    [ace] Tableau { $p } ({ $n }) top ace of diamonds
    [jack] Tableau { $p } ({ $n }) top jack of diamonds
    [queen] Tableau { $p } ({ $n }) top queen of diamonds
    [king] Tableau { $p } ({ $n }) top king of diamonds
   *[number] Tableau { $p } ({ $n }) top { $number } of diamonds
    }
home = Foundation { $p } ({ $n })
hidden = Face down
keys = Tab, arrows: focus   Enter: pick / drop   Esc: cancel
actions = D draw / recycle   U undo   N new   R restart   H help
more = F or click: foundation   A: finish   Menu or right click: options
rules = Drag down in alternating colours. Kings fill spaces.
goal = Build by suit from ace to king. M switches draw mode.
face-0 = { $rank ->
    [ace] ace of spades, face up
    [jack] jack of spades, face up
    [queen] queen of spades, face up
    [king] king of spades, face up
   *[number] { $number } of spades, face up
    }
face-1 = { $rank ->
    [ace] ace of hearts, face up
    [jack] jack of hearts, face up
    [queen] queen of hearts, face up
    [king] king of hearts, face up
   *[number] { $number } of hearts, face up
    }
face-2 = { $rank ->
    [ace] ace of clubs, face up
    [jack] jack of clubs, face up
    [queen] queen of clubs, face up
    [king] king of clubs, face up
   *[number] { $number } of clubs, face up
    }
face-3 = { $rank ->
    [ace] ace of diamonds, face up
    [jack] jack of diamonds, face up
    [queen] queen of diamonds, face up
    [king] king of diamonds, face up
   *[number] { $number } of diamonds, face up
    }
jump = 1–7 columns   J/K cards   W waste   I stock   L foundations
rank = { $rank ->
    [ace] A
    [jack] J
    [queen] Q
    [king] K
   *[number] { $number }
    }
