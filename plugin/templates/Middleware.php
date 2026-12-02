<?php

declare(strict_types=1);

namespace $PACKAGE$;

use Psr\Http\Message\ResponseInterface;
use Psr\Http\Message\ServerRequestInterface;
use Psr\Http\Server\MiddlewareInterface;
use Psr\Http\Server\RequestHandlerInterface;

/**
 * A PSR-15 middleware.
 *
 * Register it in `Configuration/RequestMiddlewares.php` of the extension.
 */
final class $NAME$ implements MiddlewareInterface
{
    /**
     * Processes the request and delegates to the next handler.
     *
     * @param ServerRequestInterface $request The incoming request.
     * @param RequestHandlerInterface $handler The next handler.
     *
     * @return ResponseInterface The response.
     */
    public function process(ServerRequestInterface $request, RequestHandlerInterface $handler): ResponseInterface
    {
        $END$

        return $handler->handle($request);
    }
}
