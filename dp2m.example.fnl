;; copy to `dp2m.fnl` to override (falls back to this file if absent)
;; evaluated by embedded LuaJIT + Fennel; ref `dp2m` global:
;;   dp2m.films  [{:slug :label :kind}]  kinds: quattro mono reversal negative bw sd-lut fp duotone
;;   dp2m.papers {:negative [...] :bw [...] :sd-lut [...] :duotone [...]}  each [{:slug :label}]
;;   dp2m.grids  [{:slug :label}]

;; Set a film slug to true to hide it in the menus
(local hidden {})

;; "Auto" print paper per film (negatives: color paper, bw: darkroom paper, sd-lut: slot, duotone: palette)
(local papers {:portra-400 :portra-endura :portra-800 :portra-endura :portra-800-p2 :portra-endura
               :gold-200 :ektacolor-edge :ektar-100 :supra-endura :verita-200d :endura-premier
               :vision3-250d :kodak-2393 :vision3-200t :kodak-2393 :pro-400h :crystal-archive
               :ilford-hp5-plus :neutral-fiber :fuji-acros-100 :selenium-tone})

{:firmware "data/DP2MV105.bin" ;; also supports DP1MV104.bin (DP1M) and DP3MV102.bin (DP3M)
 :out-dir  "out"
 :pack     "data/film_pack.bin"
 :verify   true
 :version  "2.00"

 :films (collect [_ f (ipairs dp2m.films)]
          (values f.slug {:enabled (not (. hidden f.slug)) :paper (. papers f.slug)}))

 :m5 {:grain-scale  1.0
      :halo-scale   1.0
      :grain-levels [18 32 52]   ;; low, medium (av1~14), high (1..64)
      :halo-levels  [44 96 180]  ;; low, medium, high (1..255)
      :neg-mask {:base [244 168 108] :dmax [16 12 8]} ;; c-41 raw negative mask
      :sd-lut-defaults {:grain 24
                        :grain-profile :negative ;; :negative | :slide | :bw
                        :halo 64
                        :halo-tint :crimson}}    ;; :crimson | :neutral | :amber

 :m6m {:iso50 true
       :bkt5  true
       :doom  true
       :bw-filters false      ;; show Image Processing > B&W Filter (Wratten #8..#29, Blue Top) menu
                              ;; I honestly did this by accident thinking it would be cool & now its a sunk cost so I keep it around for my wellbeing even though its entirely useless & you shuold likely leave it disabled unless you like the idea of printing portra 400 in black & white for some masochistic reason
       :peaking-threshold 44  ;; sobel thresh (lower = more sensitive)
       :zebra-threshold   242 ;; ~95% ire
       ;; apex q16 slowest shutter limit: Auto(1/50.8), 1/15, 1/30, 1/60, 1/125, 1/250, 1/500
       :min-shutter-q16 [0x0005AAAA 0x00040000 0x00050000 0x00060000 0x00070000 0x00080000 0x00090000]
       :grids (collect [_ g (ipairs dp2m.grids)] (values g.slug true))}

 ;; `dp2m stage` copies to mounted SD; for USB flashing over PTP/EOS use `dp2m cam flash out/DP2MV200.bin [--confirm]`
 :sd {:mount   "/Volumes/SIGMA DP2M"
      :package true    ;; DP1MVxxx / DP2MVxxx / DP3MVxxx.bin, stock updater (shows version)
      :firm    false   ;; loose Firm.bin, M5 debug updater
      :c78     false}} ;; loose C77FRM / C78FRM / C79FRM.bin, M6M debug updater
