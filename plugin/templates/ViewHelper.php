<?php

declare(strict_types=1);

namespace $PACKAGE$;

use TYPO3Fluid\Fluid\Core\ViewHelper\AbstractViewHelper;

/**
 * A Fluid ViewHelper.
 */
final class $NAME$ extends AbstractViewHelper
{
    /**
     * Declares the ViewHelper arguments.
     */
    public function initializeArguments(): void
    {
        $this->registerArgument('value', 'string', 'The value to process.', false, '');
    }

    /**
     * Renders the ViewHelper.
     *
     * @return string The rendered output.
     */
    public function render(): string
    {
        $END$

        return (string)$this->arguments['value'];
    }
}
