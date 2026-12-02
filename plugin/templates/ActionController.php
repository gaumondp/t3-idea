<?php

declare(strict_types=1);

namespace $PACKAGE$;

use Psr\Http\Message\ResponseInterface;
use TYPO3\CMS\Extbase\Mvc\Controller\ActionController;

/**
 * An Extbase action controller.
 */
final class $NAME$ extends ActionController
{
    /**
     * Shows the default view.
     *
     * @return ResponseInterface The rendered template.
     */
    public function indexAction(): ResponseInterface
    {
        $END$

        return $this->htmlResponse();
    }
}
