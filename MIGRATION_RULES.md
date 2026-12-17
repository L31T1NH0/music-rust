# Port rules

Behavior the port must keep exactly, learned from corrections. Every agent prompt rust-anything writes includes these rules. Edit them by hand, or add one with `rust-anything rules --add`.

- Na etapa 4, o reforço de graves deve usar apenas bass=g=5:f=110:t=q:w=0.7, sem volume=-3dB, alimiter, normalização ou compressão associada; manter o controle normal de volume e a tecla S. Mudança de comportamento autorizada pelo usuário; o Go fica como referência.
- Na etapa 6, usar uma TUI nativa de terminal com organização de app: painéis de texto, tabelas compactas, foco visível, navegação por teclado e divisórias discretas; Spotify inspira a organização de biblioteca/busca/fila/player, sem reconstruir visualmente uma interface gráfica de aplicativo.
- Correção visual após a etapa 6: evitar lateral espaçada, grandes áreas decorativas e barra de progresso de player gráfico; usar painéis textuais compactos com bordas finas, fila visível, marcador de seleção e progresso ASCII, com cores da paleta do terminal.

- Correções autorizadas após a etapa 6: as telas iniciais de YouTube/SoundCloud não exibem o histórico como resultados selecionáveis; F4 continua abrindo o histórico. A TUI enriquece as faixas locais com duração real via ffprobe em segundo plano, com cache por caminho/tamanho/mtime; tempo desconhecido aparece como —, nunca como local. O contrato gravado do backend de busca permanece intacto.

- Melhoria autorizada de navegação/apresentação: remover o teto de 10 itens por página e calcular a capacidade pela altura útil do terminal. Na raiz local abrir pastas por padrão; ao entrar em subpastas abrir arquivos por padrão. Ctrl+S/Ctrl+F continuam como alternativas manuais. Preservar a posição visível ao redimensionar. Diferenças do modelo perante o Go ficam registradas exatamente em app/known-diffs.jsonl.

- Simplificação visual solicitada pelo usuário: remover a barra global de atalhos e dicas extensas nos campos/player. Ajuda completa somente sob demanda em F8. Progresso usa uma linha textual fina na largura disponível com tempo decorrido e total; preservar estética nativa de terminal.

- Navegação inspirada no Yazi solicitada pelo usuário: ↑/↓ movem a seleção por item, ← volta à pasta pai, → abre pasta e Enter abre/toca a seleção. PgUp/PgDn mudam a página; conservar seleção ao redimensionar. Fontes à esquerda, lista ao centro, player/fila à direita quando o terminal comporta (96×14); manter fallback compacto, entradas de busca e seleção numérica. Botões do player não devem alterar o campo nem a tela de navegação.

- Revisão pedida pelo usuário: player completo em tela cheia via Ctrl+P, Esc volta sem alterar a navegação; não depender de F7. Alt+↑/↓ controla volume e Alt+←/→ busca no áudio em qualquer tela, além de botões clicáveis. A tela deve manter o visual nativo de terminal e oferecer apenas controles funcionais.
- Persistência de navegação: ao voltar/reabrir uma pasta, restaurar a pasta/música selecionada pelo caminho, inclusive com alterações de ordenação e mudanças de altura/status. Lembrar separadamente pastas e arquivos durante a sessão. A lateral esquerda acompanha o caminho escolhido e faz prévia do conteúdo da subpasta destacada, em worker e sem bloquear o desenho.
