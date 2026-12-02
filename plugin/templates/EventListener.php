<?php

declare(strict_types=1);

namespace $PACKAGE$;

use TYPO3\CMS\Core\Attribute\AsEventListener;

/**
 * Listener for a TYPO3 PSR-14 event.
 */
#[AsEventListener(identifier: '$NAME$')]
final readonly class $NAME$
{
    /**
     * Handles the event.
     *
     * @param object $event The dispatched event; replace `object` with the event class.
     */
    public function __invoke(object $event): void
    {
        $END$
    }
}
